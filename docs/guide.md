# Setup guide

This guide takes you from nothing installed to a browser app receiving your
instrument on channel 1 and your computer's audio on channel 2.

- [How it fits together](#how-it-fits-together)
- [Windows](#windows)
- [macOS](#macos)
- [Finding the right channels](#finding-the-right-channels)
- [Troubleshooting](#troubleshooting)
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
   [Finding the right channels](#finding-the-right-channels).
6. Switch routing on with the switch at the top left.

### 5. Use it in the browser

In the browser app, choose **CABLE Output (VB-Audio Virtual Cable)** as the input
device. Channel 1 is your instrument and channel 2 is the computer's audio.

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
5. Check the wires, then switch routing on with the switch at the top left.

### 5. Use it in the browser

In the browser app, choose **Channel Router** as the input device (**BlackHole 2ch**
if you installed without the driver). The app shows the name below the output
channels.

## Finding the right channels

The window shows the signal path from left to right. Sound comes in on the left, from
the inputs of your interface. It goes out on the right, to the two channels the
browser will hear. Each connection is drawn as a wire with an arrow:

- **Ch 1 (instrument):** wire the input your instrument arrives on to it.
- **Ch 2 (computer audio):** wire the loopback inputs to it. If two inputs go to the
  same channel, they are averaged.

To connect an input, click it and then click **Ch 1** or **Ch 2**. An input feeds one
channel at a time, so connecting it to the other channel moves the wire.

To remove a wire, right-click its input. You can also click the input and then press
**Remove wire** or the Delete key.

To see which input is which, switch routing on and watch the level bars next to the
inputs:

- Play your instrument. The bar that moves is the instrument input.
- Play some audio on the computer through the interface. The bars that move are the
  loopback inputs.

For an iRig HD X with loopback on, the instrument is input 3 and loopback is inputs
1 and 2. Channel Router picks that mapping by default for any interface with three or
more inputs.

### Leaving it running

On Windows, closing the window does not stop the app. It stays in the notification
area, next to the clock, and keeps routing; a Windows notification says so the first
time. Click its icon, or start Channel Router again, to open the window. To end the
app, press **Quit Channel Router** at the bottom of the window, or right-click the
icon and choose it there.

There are three ways to "stop", and they do different things:

- **Closing the window** hides it. Routing goes on.
- **The switch at the top left** turns routing off and on. The app stays open.
- **Quit Channel Router** ends the app, and routing with it.

Only one copy of the app runs. If you start it while it is already running, it asks
whether to close the running one and start again, or to keep it and show its window.
Two options answer in advance: `--replace` closes the running copy and starts, and
`--exit-if-running` ends quietly.

If you unplug your audio device, the app shows **Waiting for the device** and starts
routing again by itself when the device is back.

Tick **Open at sign-in** to have the app start hidden in the notification area when
you sign in to Windows. If routing was on when you last used it, it begins right away.
Then you never have to open the app before practicing.

When you open the app yourself, it comes back the way you left it. If routing was on,
it counts down a few seconds and switches on; switch it off during the count to
cancel. It stays off, and says why, if the output is not the one from last time or is
a real output such as speakers.

On macOS, closing the window quits the app.

### When the instrument and the computer audio are on different devices

Some interfaces appear on Windows as several 2-channel devices, for example
"Analog 1/2" and "Loopback 1/2". Choose the one with your instrument under **From**,
then click **Add a second device** and choose the one with the computer audio. The
inputs of the second device appear below the first, and you wire them the same way.

The two devices are lined up in time when routing starts. Devices that belong to the
same interface stay lined up. If you combine two separate pieces of hardware, the app
warns you: their clocks differ, so the timing between them slowly drifts.

## Troubleshooting

**"A virtual audio cable is needed"**
No virtual cable was found. Install VB-CABLE (Windows) or BlackHole 2ch (macOS), then
press **Refresh**.

**"Could not start: sample rates differ"**
Set the interface and the virtual cable to the same sample rate. See step 3 for your
system above.

**My interface shows only 2 channels in other apps but 3 here**
That is expected on Windows. Windows applies voice processing to devices it treats as
microphones, which hides channels and alters the sound. Channel Router bypasses it.
This is also why you should use the virtual cable in the browser, not the interface
directly.

**The browser hears nothing**
- Check that Channel Router says "Routing" and that the level bars next to **Ch 1** and **Ch 2** move.
- Check that the browser app is using the virtual cable's recording end (**CABLE
  Output** on Windows, **BlackHole 2ch** on macOS).
- Check that the browser has permission to use the microphone.

**My speakers went silent after installing VB-CABLE**
Windows made "CABLE Input" the default playback device. Change it back in
**Settings → System → Sound**.

**The instrument sounds delayed**
Routing adds a small delay of a few tens of milliseconds. Both channels are delayed by the same
amount, so measurements that compare the instrument with the computer audio are not
affected. Listen to your instrument through the interface's direct monitoring, not
through the browser.

The number next to **Routing** is that delay in milliseconds. **Block size**, at the
bottom right, trades delay against dropouts: a smaller block means less delay. On
Windows the choice appears only when the virtual cable accepts more than one size;
VB-CABLE accepts 128 to 480 frames.

**Dropouts counter goes up**
A few at start are normal. If it keeps climbing, choose a larger **Block size**, close
other audio-heavy apps and check that both devices use the same sample rate.

**"Waiting for the device"**
The interface or the cable is unplugged, or could not be opened. The line below the
button says why. Routing starts again by itself once the device is available.

## Uninstall

**Windows:** remove **Channel Router** under **Settings → Apps → Installed apps**. If
you used the zip or the script instead of the installer, untick **Open at sign-in**,
quit the app from its notification-area icon, then delete its folder and the Start
menu shortcut. Settings are in `%APPDATA%\channel-router`.
VB-CABLE is removed with its own setup program (**Remove Driver**).

**macOS:** delete **Channel Router.app** from `/Applications`. Settings are in
`~/Library/Application Support/channel-router`. If you used the installer, remove the
driver too, in Terminal:

```sh
sudo rm -rf /Library/Audio/Plug-Ins/HAL/ChannelRouter.driver
sudo killall coreaudiod
```
