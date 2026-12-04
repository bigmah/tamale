#!/bin/sh
# The app in the simulator against a real tamale-hub with a stand-in factory and dev on it
# (`fake_factory_page` and `fake_dev_page` in src/web/tests.rs), to look at the board and the
# verdict card. Leaves them running until Ctrl-C (or TAMALE_FAKE_SECONDS, default 600).
#
#   apple/scripts/factory.sh ["iPhone 17 Pro"]
#   apple/scripts/factory.sh --test ["iPhone 17 Pro"]   runs testTheFactorysBoardAndADevsVerdict
set -eu
test=""
if [ "${1:-}" = "--test" ]; then test=1; shift; fi
device=${1:-iPhone 17 Pro}
. "$(dirname "$0")/local-hub.sh"

seconds=${TAMALE_FAKE_SECONDS:-600}
export TAMALE_HUB_URL="ws://hub.localhost:${hub##*:}" TAMALE_HUB_KEY="$key" TAMALE_FAKE_SECONDS="$seconds"
cargo test -q --bin tamale fake_factory_page -- --ignored --nocapture >"$data/factory.log" 2>&1 &
factory_pid=$!
cargo test -q --bin tamale fake_dev_page -- --ignored --nocapture >"$data/dev.log" 2>&1 &
dev_pid=$!
trap 'kill "$factory_pid" "$dev_pid" 2>/dev/null || true; cleanup' EXIT INT TERM
for log in "$data/factory.log" "$data/dev.log"; do
  for _ in $(seq 1 100); do
    grep -q 'SID=' "$log" 2>/dev/null && break
    sleep 0.2
  done
  grep -q 'SID=' "$log" || { cat "$log"; echo "a stand-in didn't start"; exit 1; }
done

cd apple
xcodegen generate --quiet
xcrun simctl boot "$device" 2>/dev/null || true
xcrun simctl bootstatus "$device" -b >/dev/null
open -a Simulator 2>/dev/null || true
if [ -n "$test" ]; then
  xcrun simctl uninstall "$device" com.radkey.tamale 2>/dev/null || true
  TEST_RUNNER_TAMALE_DEBUG_KEY="$key" TEST_RUNNER_TAMALE_DEBUG_HUB="$hub" TEST_RUNNER_TAMALE_DEBUG_FACTORY=1 \
    xcodebuild test -project Tamale.xcodeproj -scheme Tamale \
    -only-testing:TamaleUITests/TamaleUITests/testTheFactorysBoardAndADevsVerdict \
    -destination "platform=iOS Simulator,name=$device" -derivedDataPath build/DerivedData \
    ${RESULT_BUNDLE:+-resultBundlePath "$RESULT_BUNDLE"} \
    CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= PROVISIONING_PROFILE_SPECIFIER=
  exit
fi
xcodebuild build -project Tamale.xcodeproj -scheme Tamale -destination "platform=iOS Simulator,name=$device" \
  -derivedDataPath build/DerivedData -quiet \
  CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= PROVISIONING_PROFILE_SPECIFIER=
xcrun simctl uninstall "$device" com.radkey.tamale 2>/dev/null || true
xcrun simctl install "$device" build/DerivedData/Build/Products/Debug-iphonesimulator/Tamale.app
SIMCTL_CHILD_TAMALE_DEBUG_KEY="$key" SIMCTL_CHILD_TAMALE_DEBUG_HUB="$hub" \
  xcrun simctl launch "$device" com.radkey.tamale >/dev/null
echo "The app is on $device with a factory and a dev on $hub. Ctrl-C stops them."
sleep "$seconds"
