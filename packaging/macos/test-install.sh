#!/bin/sh
# Tests the macOS installer from a clean state, the way a new user meets it.
#
#   sh packaging/macos/test-install.sh 0.2.0                         a release, published or still a draft
#   sh packaging/macos/test-install.sh ./channel-router-macos.pkg    a file
#
# It removes Channel Router and its audio driver, runs the installer, and reports
# what is on the Mac afterwards: the app, the driver, whether macOS loaded the driver,
# and whether the "Channel Router" device comes and goes with the app. It asks for an
# administrator password, and the audio service restarts twice, so sound in every app
# pauses for a moment each time. Settings are left alone.
#
# This is a tool for developers. It changes the Mac it runs on.
set -eu

app="/Applications/Channel Router.app"
driver="/Library/Audio/Plug-Ins/HAL/ChannelRouter.driver"
cli="$app/Contents/MacOS/channel-router-cli"
repo="tave-teny/channel-router"
work="${TMPDIR:-/tmp}"
work="${work%/}/channel-router-install-test"
mkdir -p "$work"

step() { printf '\n== %s\n' "$1"; }
yes_no() { if "$@" > /dev/null 2>&1; then echo yes; else echo no; fi; }
# The driver runs in a helper process of its own once the audio service loaded it.
driver_loaded() { pgrep -f "Core Audio Driver \(ChannelRouter.driver\)" > /dev/null; }
# The audio service has finished starting when the app can reach the driver; the
# helper process shows up a moment before that. This only asks, it changes nothing.
driver_ready() { "$cli" device --check > /dev/null 2>&1; }
# How many devices named "Channel Router" the app sees, counting inputs and outputs.
devices() { "$cli" list 2> /dev/null | grep -c "Channel Router" || true; }
wait_for() {   # <seconds> <command...>: waits until the command succeeds
    limit="$1"; shift
    n=0
    while [ "$n" -lt "$((limit * 2))" ] && ! "$@"; do sleep 0.5; n=$((n + 1)); done
}

[ $# -eq 1 ] || { echo "Give a version (for example 0.2.0-rc2) or the path of a .pkg file." >&2; exit 2; }
if [ -f "$1" ]; then
    pkg="$1"
else
    pkg="$work/channel-router-macos-$1.pkg"
    url="https://github.com/$repo/releases/download/v$1/channel-router-macos.pkg"
    step "Downloading channel-router-macos.pkg of v$1"
    # A release that is still a draft has no public address. The GitHub
    # command-line tool can fetch them for someone with access to the repository.
    rm -f "$pkg"
    if ! curl -fsL -o "$pkg" "$url"; then
        echo "not public; asking gh for the draft"
        gh release download "v$1" --repo "$repo" --pattern channel-router-macos.pkg --output "$pkg"
    fi
fi
echo "Installer: $pkg  ($(du -h "$pkg" | cut -f1 | tr -d ' '))"

step "What macOS thinks of the installer"
# This is the check a double-click runs into: signed with a Developer ID and notarized.
spctl --assess --type install -vv "$pkg" 2>&1 | sed 's/^/  /' || true
gatekeeper=$(yes_no spctl --assess --type install "$pkg")

step "Removing Channel Router (administrator password)"
sudo -v
pkill -x channel-router 2> /dev/null || true
sudo rm -rf "$app" "$driver"
for id in io.github.tave-teny.channel-router.pkg.app io.github.tave-teny.channel-router.pkg.driver; do
    sudo pkgutil --forget "$id" > /dev/null 2>&1 || true
done
sudo killall -9 coreaudiod 2> /dev/null || true
wait_for 10 pgrep -x coreaudiod > /dev/null
sleep 2

step "Before the install"
echo "app present: $(yes_no test -d "$app")"
echo "driver present: $(yes_no test -d "$driver")"
echo "driver loaded: $(yes_no driver_loaded)"

step "Running the installer"
sudo installer -pkg "$pkg" -target / 2>&1 | sed 's/^/  /'
wait_for 15 driver_loaded
wait_for 15 driver_ready
# Let the audio service and the apps that follow it settle after the restart.
sleep 5

step "After the install"
installed=$(yes_no test -x "$app/Contents/MacOS/channel-router")
echo "app installed: $installed"
if [ "$installed" = yes ]; then
    echo "version: $(defaults read "$app/Contents/Info" CFBundleShortVersionString)"
    echo "app accepted by macOS: $(yes_no spctl --assess --type execute "$app")"
fi
echo "driver installed: $(yes_no test -d "$driver")"
echo "driver signature valid: $(yes_no codesign --verify --strict "$driver")"
loaded=$(yes_no driver_loaded)
echo "driver loaded by the audio service: $loaded"

step "The device comes and goes with the app"
appears=no
leaves=no
if [ "$installed" = yes ] && [ "$loaded" = yes ]; then
    at_rest=$(devices)
    echo "while nothing holds it: $at_rest (expected 0)"
    # One appearance and one disappearance, each given time: the driver spaces
    # them out, and showing and hiding the device in a hurry is hard on the audio
    # service.
    "$cli" device --seconds 6 > /dev/null 2>&1 &
    sleep 3
    held=$(devices)
    echo "while the app holds it: $held (expected 2: an input and an output)"
    wait
    sleep 4
    after=$(devices)
    echo "after the app let go: $after (expected 0)"
    [ "$at_rest" -eq 0 ] && [ "$held" -eq 2 ] && appears=yes
    [ "$after" -eq 0 ] && leaves=yes
else
    echo "skipped: the app or the driver is missing"
fi

if [ "$installed" = yes ] && [ "$loaded" = yes ] && [ "$appears" = yes ] && [ "$leaves" = yes ]; then
    step "RESULT: installed and working"
    [ "$gatekeeper" = yes ] || echo "Note: macOS does not accept this installer on a double-click (not notarized)."
    exit 0
fi
step "RESULT: something is missing, see above"
exit 1
