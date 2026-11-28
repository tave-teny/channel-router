#!/bin/sh
# Installs Channel Router on macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/tave-teny/channel-router/main/install.sh | sh
#
# It downloads the latest release, puts "Channel Router.app" into /Applications and
# reports whether a virtual device is installed. It does not install any driver; the
# installer on the releases page (channel-router-macos.pkg) does.
set -eu

repo="tave-teny/channel-router"
asset="channel-router-macos.zip"
app="Channel Router.app"
dest="/Applications"

if [ "$(uname -s)" != "Darwin" ]; then
    echo "This script is for macOS. On Windows use install.ps1." >&2
    exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

url="https://github.com/$repo/releases/latest/download/$asset"
echo "Downloading $url"
curl -fsSL -o "$work/$asset" "$url"
unzip -q "$work/$asset" -d "$work/unpacked"

if [ ! -d "$work/unpacked/$app" ]; then
    echo "The archive did not contain $app" >&2
    exit 1
fi

# Close a running copy before replacing it.
pkill -x channel-router 2>/dev/null || true
rm -rf "$dest/$app"
mv "$work/unpacked/$app" "$dest/"

echo
echo "Channel Router is installed in $dest"
echo "Open it from Launchpad or Finder. It is not notarized: if macOS refuses to"
echo "open it, right-click the app and choose Open."
echo
if [ -d "/Library/Audio/Plug-Ins/HAL/ChannelRouter.driver" ]; then
    echo "Virtual device found: Channel Router"
elif [ -d "/Library/Audio/Plug-Ins/HAL/BlackHole2ch.driver" ]; then
    echo "Virtual cable found: BlackHole 2ch"
else
    echo "No virtual device was found. Channel Router needs one. Either run the"
    echo "installer, which brings the app's own device:"
    echo "    https://github.com/$repo/releases/latest/download/channel-router-macos.pkg"
    echo "or install BlackHole 2ch from https://existential.audio/blackhole/ or with:"
    echo "    brew install blackhole-2ch"
fi
echo "Setup guide: https://github.com/$repo/blob/main/docs/guide.md"
