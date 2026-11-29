# Setup guide

This guide takes you from nothing installed to a browser app receiving your
instrument on channel 1 and your computer's audio on channel 2.

Already installed? [Using Channel Router](using.md) explains the window, the wires,
what closing and quitting do, and what to do when something does not work.

- [How it fits together](#how-it-fits-together)
- [Windows](#windows)
- [macOS](#macos)
- [Uninstall](#uninstall)

## How it fits together

Three pieces are involved:

1. **Your audio interface**, with its loopback feature on. Loopback makes the
   interface send the computer's audio back to the computer as extra input channels.
2. **A virtual audio cable.** It is a pretend device with two ends: what is played
   into one end can be recorded from the other. You install it once.
3. **Channel Router.** It listens to all channels of the interface, picks the ones
   you choose and plays them into the virtual cable.

The browser records from the other end of the virtual cable. It sees an ordinary
2-channel device, which is all a browser can handle.

Channel Router must be running, and routing, whenever the browser app needs the
audio.

## Windows

### 1. Install Channel Router

Download `channel-router-windows-x64-setup.exe` from the
[releases page](https://github.com/tave-teny/channel-router/releases) and run it.

- It installs for your user account and does not need administrator rights.
- The first time you run it, Windows SmartScreen may say the app is unrecognized,
  because the installer is not code-signed. Choose **More info → Run anyway**.
- If VB-CABLE is not installed yet, the installer shows a ticked option to download
  and install it. Leave it ticked unless you want to install it yourself.

Channel Router then appears in the Start menu and under **Settings → Apps →
Installed apps**, where you can remove it later.

### 2. VB-CABLE, the virtual cable

VB-CABLE is a donationware made by VB-Audio (www.vb-cable.com). All participations
are welcome; if you find it useful, please support its author.

If you let the installer handle it, Windows asks once for administrator approval and
VB-Audio's own setup program installs the driver. The installer downloads it from
VB-Audio and does not change it.

To install it yourself instead:

1. Download the driver pack from <https://vb-audio.com/Cable/>.
2. Extract **all** files from the zip.
3. Right-click `VBCABLE_Setup_x64.exe` and choose **Run as administrator**, then
   press **Install Driver**.
4. Restart the computer if the installer asks you to.

After installing, check your default playback device in **Settings → System →
Sound**. Windows sometimes switches it to "CABLE Input", which makes your speakers go
quiet. Set it back to your interface or speakers.

#### Without the installer

Download `channel-router-windows-x64.zip` from the releases page, unpack it anywhere
and run `channel-router.exe`. Or let a script download and unpack it for you, in
PowerShell:

```powershell
irm https://raw.githubusercontent.com/tave-teny/channel-router/main/install.ps1 | iex
```

Either way, install VB-CABLE yourself as described above.

### 3. Match the sample rates

The interface and VB-CABLE must use the same sample rate.

1. Open **Settings → System → Sound → More sound settings**.
2. On the **Playback** tab open **CABLE Input → Properties → Advanced** and note the
   rate, for example 48000 Hz.
3. On the **Recording** tab open your interface's **Properties → Advanced** and choose
   the same rate.

### 4. Route

1. Switch loopback on at your interface.
2. Open Channel Router.
3. **From:** choose your audio device.
4. **To:** VB-CABLE is picked automatically and marked "Recommended". If it is not,
   choose **CABLE Input**.
5. Check the wires as described in
   [Finding the right channels](using.md#finding-the-right-channels).
6. Switch routing on with the switch at the top left.

### 5. Use it in the browser

In the browser app, choose **CABLE Output (VB-Audio Virtual Cable)** as the input
device. Channel 1 is your instrument and channel 2 is the computer's audio.

From here on, see [Using Channel Router](using.md).

## macOS

The macOS build has been tested with an iRig HD X and BlackHole 2ch. There the
interface shows up as one device with three inputs.

There are two ways to install. The installer is the complete setup; the disk image
is the app alone.

### 1. Install Channel Router

**With the installer (recommended).**

1. Download `channel-router-macos.pkg` from the
   [releases page](https://github.com/tave-teny/channel-router/releases).
2. Open it and follow the steps. It asks for an administrator password.

It installs the app into **Applications** and the app's own virtual device,
**Channel Router**. The device shows up in other apps while Channel Router is open
and goes away when you quit it. You do not need BlackHole. At the end the installer
restarts the audio service, so sound in every app pauses for a moment.

**With the disk image, without the driver.**

1. Download `channel-router-macos.dmg` from the same page.
2. Open it. A window shows **Channel Router** next to the **Applications** folder.
3. Drag **Channel Router** onto **Applications**, then eject the disk image.

This way you need a virtual cable of your own, see step 2.

Neither file is notarized. If macOS refuses to open it, right-click it and choose
**Open**, then confirm. On recent versions of macOS you may instead have to allow it
under **System Settings → Privacy & Security**.

The first time it starts routing, macOS asks for permission to use the microphone.
Allow it; an audio interface counts as a microphone.

If you prefer Terminal, this downloads the zip from the same release and puts the app
into `/Applications`:

```sh
curl -fsSL https://raw.githubusercontent.com/tave-teny/channel-router/main/install.sh | sh
```

### 2. Install BlackHole 2ch (only without the installer)

Either download the installer from <https://existential.audio/blackhole/> or, with
Homebrew:

```sh
brew install blackhole-2ch
```

BlackHole is free and open source. Please consider supporting its author.

### 3. Sample rates

Nothing to do: when routing starts, Channel Router switches the virtual device to the
sample rate of your interface. If it reports that the sample rates differ, open
**Audio MIDI Setup** and set both devices to the same rate.

### 4. Route

1. Switch loopback on at your interface.
2. Open Channel Router.
3. **From:** choose your audio device.
4. **To:** **Channel Router** is picked automatically, or **BlackHole 2ch** if you
   installed without the driver. A check mark shows that the choice is a good one.
5. Check the wires as described in
   [Finding the right channels](using.md#finding-the-right-channels), then switch
   routing on with the switch at the top left.

### 5. Use it in the browser

In the browser app, choose **Channel Router** as the input device (**BlackHole 2ch**
if you installed without the driver). The app shows the name below the output
channels.

From here on, see [Using Channel Router](using.md).

## Uninstall

**Windows:** remove **Channel Router** under **Settings → Apps → Installed apps**. If
you used the zip or the script instead of the installer, untick **Open at sign-in**,
quit the app with **Quit Channel Router**, then delete its folder and the Start
menu shortcut. Settings are in `%APPDATA%\channel-router`.
VB-CABLE is removed with its own setup program (**Remove Driver**).

**macOS:** untick **Open at login**, quit the app with **Quit Channel Router**, then
delete **Channel Router.app** from `/Applications`. Settings are in
`~/Library/Application Support/channel-router`. If you used the installer, remove the
driver too, in Terminal:

```sh
sudo rm -rf /Library/Audio/Plug-Ins/HAL/ChannelRouter.driver
sudo killall coreaudiod
```
