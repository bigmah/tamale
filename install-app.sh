#!/bin/sh
# Installs Tamale.app, tamale's desktop app, on a Mac, and brings it up to date: the same
# line does both.
#
#   curl -fsSL https://raw.githubusercontent.com/bigmah/tamale/main/install-app.sh | sh
#
# The app comes from tamale's releases, where web/macos/release.sh puts it: signed with a
# Developer ID and notarized, so this Mac needs no Xcode and no Rust, and what macOS was
# asked to allow one version (Screen Recording, the camera and the rest) it goes on allowing
# the next. It's whole: tamale itself is inside, and Remote Macs with its microphone driver
# and its camera extension. It goes in /Applications, which is where macOS takes a camera
# extension from. `tamale update` runs this as well when the app is there.
#
#   --force    install the release's app whatever version is there now
#   --update   only bring up to date an app that came from a release, and leave one built
#              from the source alone: what `tamale update` asks for
#   --quiet    say only what was done, in a line
#
# Environment:
#   TAMALE_APP_DIR             the folder to put the app in (default: /Applications)
#   TAMALE_APP_URL             a Tamale.zip to install in place of the latest release's
#   TAMALE_APP_ANY_SIGNATURE   set to 1, takes an app that macOS wouldn't open from a
#                              download (one signed ad hoc, say): for trying this out with
#                              a build of your own
#   NO_COLOR                   no colours or emoji
set -u

REPO="${TAMALE_REPO:-bigmah/tamale}"
tmp=

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-}" != dumb ]; then
    FANCY=1
    ESC=$(printf '\033')
    RESET="${ESC}[0m" BOLD="${ESC}[1m" DIM="${ESC}[2m" RED="${ESC}[31m" GREEN="${ESC}[38;5;71m"
    C1="${ESC}[38;5;220m" C2="${ESC}[38;5;214m" C3="${ESC}[38;5;208m" C4="${ESC}[38;5;202m"
    TAMALE="🫔 "
else
    FANCY=0
    ESC=''
    RESET='' BOLD='' DIM='' RED='' GREEN='' C1='' C2='' C3='' C4='' TAMALE=''
fi

say() { printf '%s\n' "$*"; }

cleanup() {
    [ "$FANCY" = 1 ] && printf '%s' "${ESC}[?25h"
    [ -n "$tmp" ] && rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

fail() {
    if $quiet; then
        say "Tamale.app: $*" >&2
    else
        say "  ${RED}${BOLD}✗${RESET} $*" >&2
    fi
    exit 1
}

banner() {
    say ""
    say "${C1}${BOLD}   _                    _       ${RESET}"
    say "${C2}${BOLD}  | |_ __ _ _ __  __ _ | | ___  ${RESET}"
    say "${C3}${BOLD}  |  _/ _\` | '  \\/ _\` || |/ -_) ${RESET}"
    say "${C4}${BOLD}   \\__\\__,_|_|_|_\\__,_||_|\\___| ${RESET}"
    say ""
    say "  ${TAMALE}${DIM}the app, for your Mac${RESET}"
    say ""
}

# Shows a spinner with rotating kitchen steps until process $1 exits.
spin() {
    pid=$1
    if $quiet; then
        return
    fi
    if [ "$FANCY" = 0 ]; then
        say "  Downloading Tamale.app..."
        return
    fi
    printf '%s' "${ESC}[?25l"
    tick=0
    while kill -0 "$pid" 2>/dev/null; do
        case $((tick / 12 % 5)) in
            0) step="🌽 husking the corn" ;;
            1) step="🥣 mixing the masa" ;;
            2) step="🔥 adding the filling" ;;
            3) step="🍃 wrapping it in husks" ;;
            4) step="🫔 steaming" ;;
        esac
        case $((tick % 10)) in
            0) f=⠋ ;; 1) f=⠙ ;; 2) f=⠹ ;; 3) f=⠸ ;; 4) f=⠼ ;;
            5) f=⠴ ;; 6) f=⠦ ;; 7) f=⠧ ;; 8) f=⠇ ;; 9) f=⠏ ;;
        esac
        printf '\r  %s%s%s %s...%s' "$C2" "$f" "$RESET" "$step" "${ESC}[K"
        tick=$((tick + 1))
        sleep 0.1
    done
    printf '\r%s%s' "${ESC}[K" "${ESC}[?25h"
}

# From tamale's releases only what https brings; a zip you name yourself, however it's reached.
fetch() {
    if [ -n "${TAMALE_APP_URL:-}" ]; then
        curl -fsSL "$1" -o "$2"
    else
        curl --proto '=https' --tlsv1.2 -fsSL "$1" -o "$2"
    fi
}

# The version an app bundle says it is; nothing when there's no such app.
version_of() {
    # PlistBuddy answers for a file that isn't there with a remark about making one.
    [ -f "$1/Contents/Info.plist" ] || return 0
    /usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$1/Contents/Info.plist" 2>/dev/null || true
}

# The developer team that signed an app; nothing for one signed ad hoc, or not at all.
team_of() {
    codesign -dv "$1" 2>&1 | sed -n -e '/^TeamIdentifier=not set$/d' -e 's/^TeamIdentifier=//p'
}

# Whether version $1 is newer than $2.
newer() {
    [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -n 1)" = "$1" ]
}

# What's said when there's nothing to do, or once it's done.
outcome() {
    if $quiet; then
        say "$1"
    else
        say "  ${GREEN}${BOLD}✔${RESET} ${BOLD}$1${RESET}${2:+ ${DIM}($2)${RESET}}"
        say ""
    fi
}

# All of it is in a function, so the shell has read the whole script before it runs any: one
# cut short on its way here does nothing.
main() {
    force=false
    update=false
    quiet=false
    for arg in "$@"; do
        case "$arg" in
            --force) force=true ;;
            --update) update=true ;;
            --quiet) quiet=true ;;
            *)
                say "usage: install-app.sh [--force] [--update] [--quiet]" >&2
                exit 2
                ;;
        esac
    done

    [ "$(uname -s)" = Darwin ] || fail "Tamale.app is a Mac app, and this isn't a Mac."
    os=$(sw_vers -productVersion)
    [ "${os%%.*}" -ge 14 ] || fail "Tamale.app needs macOS 14 or later (this Mac has $os)."

    dir="${TAMALE_APP_DIR:-/Applications}"
    target="$dir/Tamale.app"
    installed=$(version_of "$target")
    installed_team=
    if [ -d "$target" ]; then
        installed_team=$(team_of "$target")
    fi
    if $update; then
        [ -d "$target" ] || exit 0
        if [ -z "$installed_team" ]; then
            outcome "$target was built from the source, so it's left as it is."
            exit 0
        fi
    fi

    $quiet || banner

    # The newest release that has the app: a release may be out a while before its app is.
    url="${TAMALE_APP_URL:-}"
    latest=
    if [ -z "$url" ]; then
        url=$(curl --proto '=https' --tlsv1.2 -fsSL "https://api.github.com/repos/$REPO/releases?per_page=30" 2>/dev/null |
            grep -o "https://github.com/$REPO/releases/download/[^\"]*/Tamale\.zip" | head -n 1)
        if [ -n "$url" ]; then
            latest=$(printf '%s' "$url" | sed -e 's|.*/download/||' -e 's|/Tamale\.zip$||' -e 's|^v||')
        else
            # GitHub's list may be out of reach, or closed for now to an address that asked a lot.
            url="https://github.com/$REPO/releases/latest/download/Tamale.zip"
        fi
    fi
    if [ -n "$latest" ] && [ -n "$installed" ] && ! $force && ! newer "$latest" "$installed"; then
        outcome "Tamale.app $installed is the latest version." "$target"
        exit 0
    fi

    tmp=$(mktemp -d "${TMPDIR:-/tmp}/tamale-app.XXXXXX") || fail "Couldn't make a folder to work in."
    # stdin may be this very script (curl | sh), so keep the download off it.
    fetch "$url" "$tmp/Tamale.zip" </dev/null 2>"$tmp/log" &
    spin $!
    if ! wait $!; then
        fail "Couldn't download $url ($(tr -d '\n' <"$tmp/log")). If tamale's releases have no app yet, build it from the source: sh web/macos/package.sh --install"
    fi

    mkdir "$tmp/app"
    ditto -x -k "$tmp/Tamale.zip" "$tmp/app" 2>/dev/null || fail "What was downloaded isn't a zip."
    app="$tmp/app/Tamale.app"
    [ -d "$app" ] || fail "What was downloaded has no Tamale.app in it."
    version=$(version_of "$app")
    [ -n "$version" ] || fail "The downloaded app doesn't say what version it is."
    if [ -n "$installed" ] && ! $force && ! newer "$version" "$installed"; then
        outcome "Tamale.app $installed is the latest version." "$target"
        exit 0
    fi

    # It has to be whole, opened by macOS without a question, for this Mac's processor, and
    # from whoever made the one it replaces.
    codesign --verify --deep --strict "$app" 2>/dev/null || fail "The downloaded app's signature is broken."
    if [ "${TAMALE_APP_ANY_SIGNATURE:-}" != 1 ]; then
        spctl --assess --type execute "$app" 2>/dev/null ||
            fail "The downloaded app isn't notarized: macOS wouldn't open it."
        team=$(team_of "$app")
        if [ -n "$installed_team" ] && [ "$team" != "$installed_team" ]; then
            fail "The downloaded app is signed by another developer (${team:-nobody}) than the one that's installed ($installed_team). Nothing was changed. Remove $target first if that's meant."
        fi
    fi
    arch=$(uname -m)
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
        arch=arm64
    fi
    case "$(file -b "$app/Contents/MacOS/tamale-web")" in
        *"$arch"*) ;;
        *) fail "This release's app isn't built for this Mac's processor ($arch). Build it from the source: sh web/macos/package.sh --install" ;;
    esac

    mkdir -p "$dir" 2>/dev/null
    if [ ! -d "$dir" ] || [ ! -w "$dir" ]; then
        fail "Can't write to $dir. Run this as an administrator, or set TAMALE_APP_DIR to another folder."
    fi
    # The new one is whole beside the old before the old is moved out of the way, and the old
    # goes back if the new can't take its place. An app that's open goes on running what it
    # was started from.
    rm -rf "$target.new"
    ditto "$app" "$target.new" || fail "Couldn't copy the app to $dir."
    if [ -e "$target" ]; then
        mv "$target" "$tmp/old.app" || {
            rm -rf "$target.new"
            fail "Couldn't replace $target."
        }
    fi
    if ! mv "$target.new" "$target"; then
        [ -e "$tmp/old.app" ] && mv "$tmp/old.app" "$target"
        rm -rf "$target.new"
        fail "Couldn't put the app in $dir."
    fi

    open=false
    if pgrep -f "$target/Contents/MacOS/tamale-web" >/dev/null 2>&1; then
        open=true
    fi
    if $quiet; then
        if [ "$installed" = "$version" ]; then
            say "Installed Tamale.app $version again ($target)."
        elif [ -n "$installed" ]; then
            say "Updated Tamale.app $installed → $version ($target)."
        else
            say "Installed Tamale.app $version ($target)."
        fi
        if $open; then
            say "Tamale is open: quit it and open it again for $version."
        fi
        exit 0
    fi

    outcome "Tamale $version is ready!" "installed to $target"
    if $open; then
        say "  Tamale is open: quit it and open it again for $version."
    else
        say "  Open it from your applications, or with:"
        say ""
        say "    ${BOLD}open -a Tamale${RESET}"
    fi
    say ""
    if [ -z "$installed" ]; then
        say "  Your sessions are in its list, and your other Macs under ${BOLD}Remote Macs${RESET}."
        say "  macOS asks before it shows this Mac's screen or uses its camera, the first time."
        say ""
    fi
    if [ "$dir" = /Applications ] && [ -d "$HOME/Applications/Tamale.app" ]; then
        say "  ${DIM}There's another Tamale in ~/Applications, built from the source. Remove it, so${RESET}"
        say "  ${DIM}that the Dock and Spotlight open this one.${RESET}"
        say ""
    fi
    say "  ${BOLD}tamale update${RESET}, or this line again, brings it up to date."
    say ""
}

main "$@"
