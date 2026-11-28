# Signing and notarizing the macOS release

Without any of this the release still builds: the app, the driver and the installer
get an ad-hoc signature, and macOS asks the user to allow them by hand. With it,
`channel-router-macos.pkg` and `channel-router-macos.dmg` open without a warning.

Three things are needed, and each is made once.

| What | Used for | Where it comes from |
| --- | --- | --- |
| "Developer ID Application" certificate | the app, the driver, the disk image | Xcode or developer.apple.com |
| "Developer ID Installer" certificate | the installer package | Xcode or developer.apple.com |
| App Store Connect API key (`.p8`) | notarization | App Store Connect |

## 1. Make the two certificates

This step cannot be scripted with an individual API key: Apple's API refuses such a
key for anything to do with certificates. Only the account holder can create
Developer ID certificates.

In Xcode: **Settings → Accounts →** your team **→ Manage Certificates →** the **+**
button, once for **Developer ID Application** and once for **Developer ID
Installer**. They land in the login keychain.

Check that both are there:

```sh
security find-identity -v | grep "Developer ID"
```

## 2. Make the API key

In App Store Connect: **Users and Access → Integrations**. Either kind of key works
for notarization. A team key comes with an issuer ID; an individual key has none.
Download the `.p8` file; it can be downloaded only once.

Check that Apple accepts it (leave `--issuer` out for an individual key):

```sh
xcrun notarytool history --key ApiKey_XXXX.p8 --key-id XXXX
```

## 3a. Build a signed release on this Mac

```sh
cargo build --release
SIGN_IDENTITY="Developer ID Application: NAME (TEAMID)" \
INSTALLER_IDENTITY="Developer ID Installer: NAME (TEAMID)" \
NOTARY_KEY=/path/to/ApiKey_XXXX.p8 NOTARY_KEY_ID=XXXX \
    sh packaging/macos/package.sh 0.2.0 target/release dist
```

Notarization takes a few minutes per file. To check the result:

```sh
spctl --assess --type install -vv dist/channel-router-macos.pkg
xcrun stapler validate dist/channel-router-macos.dmg
```

## 3b. Let GitHub Actions sign the release

Export the two certificates with their private keys from Keychain Access as one
`.p12` file with a password, then store five secrets in the repository
(**Settings → Secrets and variables → Actions**):

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATES_P12` | the `.p12` file, base64: `base64 -i certificates.p12` |
| `MACOS_CERTIFICATES_PASSWORD` | its password |
| `MACOS_NOTARY_KEY_P8` | the text of the `.p8` file |
| `MACOS_NOTARY_KEY_ID` | the key ID |
| `MACOS_NOTARY_ISSUER` | the issuer ID; leave unset for an individual key |

The release workflow signs and notarizes when `MACOS_CERTIFICATES_P12` is set, and
builds unsigned when it is not.

## What gets signed how

- The app and `channel-router-cli` are signed with the hardened runtime and
  `entitlements.plist`, which asks for audio input. Without that entitlement a
  notarized app gets silence from every input device.
- The driver is signed with the hardened runtime and no entitlements.
- The installer and the disk image are notarized and stapled, so they pass without
  a network connection. The zip holds the same signed app but cannot carry a
  stapled ticket; macOS checks it online on first launch.

The signature shows the name of the Apple developer account.
