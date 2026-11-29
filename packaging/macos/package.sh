#!/bin/sh
# Builds the macOS deliverables from already compiled binaries.
#
#   packaging/macos/package.sh <version> <binary-dir> <output-dir>
#
# <binary-dir> must hold channel-router and channel-router-cli. The script writes
# three files into <output-dir>:
#
#   channel-router-macos.pkg   installer: the app and its audio driver
#   channel-router-macos.dmg   the app alone, to drag into Applications
#   channel-router-macos.zip   the app alone, for people and scripts that prefer it
#
# The installer is the complete setup: it puts the app into /Applications and the
# driver of the "Channel Router" device into /Library/Audio/Plug-Ins/HAL. The dmg
# and the zip carry no driver; with them the app uses another virtual cable, such
# as BlackHole.
#
# By default everything gets an ad-hoc signature, which Apple silicon needs to run
# the app at all, and nothing is notarized. Signing for distribution is switched on
# through the environment; packaging/macos/SIGNING.md has the whole procedure.
#
#   SIGN_IDENTITY        a "Developer ID Application" identity: app, driver, dmg
#   INSTALLER_IDENTITY   a "Developer ID Installer" identity: the installer
#   NOTARY_KEY           path of an App Store Connect API key (.p8); with
#   NOTARY_KEY_ID        its ID, the installer and the dmg are sent to Apple for
#   NOTARY_ISSUER        notarization and get the ticket stapled. The issuer is
#                        only needed for a team key.
set -eu

version="$1"
bin_dir="$2"
out_dir="$3"

root="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

app_name="Channel Router.app"
app="$work/app/$app_name"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin_dir/channel-router" "$bin_dir/channel-router-cli" "$app/Contents/MacOS/"
cp "$root/assets/icon.icns" "$app/Contents/Resources/"
sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
if [ -n "${SIGN_IDENTITY:-}" ]; then
    # The command-line tool first, then the app around it. Both record sound, which
    # the hardened runtime only allows with the entitlement.
    for target in "$app/Contents/MacOS/channel-router-cli" "$app"; do
        codesign --force --options runtime --timestamp \
            --entitlements "$root/packaging/macos/entitlements.plist" \
            --sign "$SIGN_IDENTITY" "$target"
    done
else
    codesign --force --deep --sign - "$app"
fi

# Sends a file to Apple for notarization and staples the ticket to it, if an API key
# was given. Apple only accepts files signed with a Developer ID.
notarize() {
    [ -n "${NOTARY_KEY:-}" ] || return 0
    if [ -n "${NOTARY_ISSUER:-}" ]; then
        xcrun notarytool submit "$1" --wait \
            --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER"
    else
        xcrun notarytool submit "$1" --wait --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID"
    fi
    xcrun stapler staple "$1"
}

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
if [ -n "${SIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --sign "$SIGN_IDENTITY" "$out_dir/channel-router-macos.dmg"
fi
notarize "$out_dir/channel-router-macos.dmg"

# pkg: the app and the driver, each as a component of one installer.
installer="$root/packaging/macos/installer"
sh "$root/driver/build.sh" "$work/driver" > /dev/null

# A component package must not go looking for the bundle elsewhere on the disk, or a
# copy in some other folder would be updated instead of the one in /Applications.
# It also always replaces what is installed, whatever version that is.
component() {   # <root> <identifier> <install-location> <scripts> <output>
    pkgbuild --analyze --root "$1" "$work/component.plist" > /dev/null
    for key in BundleIsRelocatable BundleIsVersionChecked; do
        /usr/libexec/PlistBuddy -c "Delete :0:$key" "$work/component.plist" 2> /dev/null || true
        /usr/libexec/PlistBuddy -c "Add :0:$key bool false" "$work/component.plist"
    done
    pkgbuild --quiet --root "$1" --component-plist "$work/component.plist" \
        --identifier "$2" --version "$version" --install-location "$3" \
        --scripts "$4" "$5"
}
mkdir -p "$work/pkg/app-root" "$work/pkg/driver-root" "$work/pkg/parts" "$work/pkg/resources"
cp -R "$app" "$work/pkg/app-root/"
cp -R "$work/driver/ChannelRouter.driver" "$work/pkg/driver-root/"
component "$work/pkg/app-root" io.github.tave-teny.channel-router.pkg.app \
    /Applications "$installer/scripts-app" "$work/pkg/parts/app.pkg"
component "$work/pkg/driver-root" io.github.tave-teny.channel-router.pkg.driver \
    /Library/Audio/Plug-Ins/HAL "$installer/scripts-driver" "$work/pkg/parts/driver.pkg"

cp "$installer/welcome.html" "$work/pkg/resources/"
cp "$root/LICENSE" "$work/pkg/resources/LICENSE.txt"
sed "s/@VERSION@/$version/g" "$installer/distribution.xml" > "$work/pkg/distribution.xml"
rm -f "$out_dir/channel-router-macos.pkg"
if [ -n "${INSTALLER_IDENTITY:-}" ]; then
    productbuild --quiet --sign "$INSTALLER_IDENTITY" \
        --distribution "$work/pkg/distribution.xml" --resources "$work/pkg/resources" \
        --package-path "$work/pkg/parts" "$out_dir/channel-router-macos.pkg"
else
    productbuild --quiet \
        --distribution "$work/pkg/distribution.xml" --resources "$work/pkg/resources" \
        --package-path "$work/pkg/parts" "$out_dir/channel-router-macos.pkg"
fi
notarize "$out_dir/channel-router-macos.pkg"

echo "Wrote channel-router-macos.pkg, .dmg and .zip into $out_dir"
