#!/bin/sh
# Builds the macOS deliverables from already compiled binaries.
#
#   packaging/macos/package.sh <version> <binary-dir> <output-dir>
#
# <binary-dir> must hold channel-router and channel-router-cli. The script writes
# channel-router-macos.dmg and channel-router-macos.zip into <output-dir>.
#
# The dmg opens to the app next to a shortcut to /Applications, so installing is one
# drag. The zip holds the same app for people and scripts that prefer it.
#
# The app gets an ad-hoc signature, which Apple silicon needs to run it at all. It is
# not a Developer ID signature and nothing here is notarized.
set -eu

version="$1"
bin_dir="$2"
out_dir="$3"

root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

app_name="Channel Router.app"
app="$work/app/$app_name"
mkdir -p "$app/Contents/MacOS"
cp "$bin_dir/channel-router" "$bin_dir/channel-router-cli" "$app/Contents/MacOS/"
sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
codesign --force --deep --sign - "$app"

mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd)"

# zip: the app with the readme and license beside it.
mkdir "$work/zip"
cp -R "$app" "$work/zip/"
cp "$root/README.md" "$root/LICENSE" "$work/zip/"
rm -f "$out_dir/channel-router-macos.zip"
(cd "$work/zip" && zip -q -r -y "$out_dir/channel-router-macos.zip" .)

# dmg: the app and a shortcut to the Applications folder to drag it onto.
mkdir "$work/dmg"
cp -R "$app" "$work/dmg/"
ln -s /Applications "$work/dmg/Applications"
rm -f "$out_dir/channel-router-macos.dmg"
hdiutil create -quiet -volname "Channel Router" -srcfolder "$work/dmg" -ov -format UDZO \
    "$out_dir/channel-router-macos.dmg"

echo "Wrote $out_dir/channel-router-macos.dmg and $out_dir/channel-router-macos.zip"
