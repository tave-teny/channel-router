#!/bin/sh
# Builds the Channel Router audio driver for macOS: target/driver/ChannelRouter.driver
#
#   driver/build.sh
#
# Needs only the Xcode command line tools. The result is signed ad hoc, which is
# enough to load it on the Mac that built it. For a build to hand out, set
# SIGN_IDENTITY to a "Developer ID Application" identity.
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
out="${1:-$here/../target/driver}"
version="1.0.0"
bundle_id="io.github.tave-teny.channel-router.driver"
bundle="$out/ChannelRouter.driver"

rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"

# The device is called "Channel Router", has two channels and exists only while the
# app keeps it acquired (kBox_AppControlled; see README.md).
clang -bundle -O2 \
    -arch arm64 -arch x86_64 -mmacosx-version-min=11.0 \
    -DDEBUG=0 \
    -DkNumber_Of_Channels=2 \
    -DkDriver_Name='"Channel Router"' \
    -DkHas_Driver_Name_Format=false \
    -DkDevice_Name='"Channel Router"' \
    -DkDevice2_Name='"Channel Router Mirror"' \
    -DkManufacturer_Name='"Channel Router"' \
    -DkBox_Name='"Channel Router"' \
    -DkPlugIn_BundleID="\"$bundle_id\"" \
    -DkPlugIn_Icon='"ChannelRouter.icns"' \
    -DkBox_Aquired=false \
    -DkBox_AppControlled=true \
    -framework CoreAudio -framework CoreFoundation -framework Accelerate \
    -o "$bundle/Contents/MacOS/ChannelRouter" \
    "$here/BlackHole.c"

sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$bundle/Contents/Info.plist"
cp "$here/ChannelRouter.icns" "$bundle/Contents/Resources/"

if [ -n "${SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$bundle"
else
    codesign --force --sign - "$bundle"
fi
echo "Built $bundle"
