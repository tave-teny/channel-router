#!/bin/sh
# Builds the driver and installs it on this Mac, for development.
#
#   driver/install.sh             build and install
#   driver/install.sh --remove    uninstall
#
# It asks for an administrator password and restarts the audio server, which
# interrupts sound in every app for a moment.
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
dest="/Library/Audio/Plug-Ins/HAL/ChannelRouter.driver"

if [ "${1:-}" = "--remove" ]; then
    sudo rm -rf "$dest"
    sudo killall -9 coreaudiod
    echo "Removed $dest"
    exit 0
fi

"$here/build.sh"
sudo mkdir -p "$(dirname "$dest")"
sudo rm -rf "$dest"
sudo cp -R "$here/../target/driver/ChannelRouter.driver" "$dest"
sudo chown -R root:wheel "$dest"
sudo killall -9 coreaudiod
echo "Installed $dest"
echo "The device appears while Channel Router is open."
