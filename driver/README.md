# Channel Router audio driver (macOS)

This is the app's own virtual device on macOS. Other apps see it as an input and an
output named **Channel Router**, with two channels. What Channel Router plays into it
comes out of its input side, so a browser can record it.

The device exists only while Channel Router is open. The app can also leave it off
(the "Channel Router device" checkbox), and then it uses another virtual cable such as
BlackHole.

## Where it comes from

The driver is [BlackHole](https://github.com/ExistentialAudio/BlackHole) by
Existential Audio Inc., version 0.7.1 (commit `6008d29`), licensed under GPL-3.0, the
same license as this project. `BlackHole.c` is their file with a few changes, each
marked with a `Channel Router:` comment:

- **`kBox_AppControlled`.** BlackHole already publishes its device through a "box"
  that can be acquired and released. With this option the box starts released, so no
  device shows until an app acquires it.
- **Keep-alive.** The app sets the box's acquired property to 1 once a second. If no
  such request arrives for `kBox_KeepAliveSeconds` (4), the driver releases the box by
  itself. That removes the device when the app quit without saying so, or crashed.
- **Spaced-out changes.** The device appears or disappears at most once in
  `kBox_MinChangeIntervalMs` (1500 ms), however often an app asks. A request only
  records what the app wants; the change and its notifications happen later, on a
  queue of the driver's own. Every change makes the audio server and every app that
  listens rebuild their device lists, and changes in quick succession, right after the
  audio server had started, once left it unresponsive until the Mac was restarted.
- **No stored state.** BlackHole saves the acquired state so it survives a restart of
  the audio server. Here it is never saved: the state belongs to the running app.
  This also avoids a deadlock in the unmodified code, where the driver writes the
  setting while the audio server is rebuilding its device list and each waits for the
  other; the audio server then hangs until it is restarted.
- **`kBox_Name`.** The box name is a build option.

Everything else, including the names and the channel count, is set through
BlackHole's own build options in `build.sh`.

`ChannelRouter.icns` is this project's own icon.

## How the app talks to it

No private channel is involved. The app finds the box whose UID is
`Channel Router_UID` and sets `kAudioBoxPropertyAcquired` on it with
`AudioObjectSetPropertyData`. See `src/own_device.rs`. From a terminal:

```sh
channel-router-cli device      # shows the device until Ctrl+C
```

## Build and install

```sh
driver/build.sh        # makes target/driver/ChannelRouter.driver
driver/install.sh      # builds, installs and restarts the audio server
driver/install.sh --remove
```

Building needs only the Xcode command line tools. Installing copies the driver to
`/Library/Audio/Plug-Ins/HAL`, which needs an administrator password, and restarts
the audio server, which interrupts sound in every app for a moment.

A driver built this way is signed ad hoc. Set `SIGN_IDENTITY` for `build.sh` to sign
it with a Developer ID.

Users get the driver from the installer, `channel-router-macos.pkg`, which
`packaging/macos/package.sh` builds together with the app.
