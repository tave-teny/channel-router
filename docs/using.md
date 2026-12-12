# Using Channel Router

This is for when Channel Router is installed. To install it, or the virtual cable it
needs, see the [setup guide](guide.md).

- [The window](#the-window)
- [Finding the right channels](#finding-the-right-channels)
- [Switching routing on and off](#switching-routing-on-and-off)
- [Closing, quitting and leaving it running](#closing-quitting-and-leaving-it-running)
- [When the instrument and the computer audio are on different devices](#when-the-instrument-and-the-computer-audio-are-on-different-devices)
- [Several routes at once](#several-routes-at-once)
- [More than two output channels](#more-than-two-output-channels)
- [Reading the delay](#reading-the-delay)
- [Updates](#updates)
- [Troubleshooting](#troubleshooting)

## The window

From top to bottom:

- **The switch and the state.** The switch at the top left turns routing off and on.
  Next to it the app says what it is doing: **Routing** with the delay in
  milliseconds, **Waiting for the device**, or **Off** with the reason. **Block size**
  sits at the right of the same line where there is a choice.
- **The path.** Sound comes in on the left, from the inputs of your audio device, and
  goes out on the right, to the channels the other app will hear. Each connection is
  drawn as a wire with an arrow. While routing is off the wires are dimmed.
- **Add a route**, for a second route; see
  [Several routes at once](#several-routes-at-once).
- **Settings.** **Open at sign-in** (**Open at login** on macOS), **Check for
  updates**, the version number, and **Help**.
- **Quit Channel Router**, because closing the window does not end the app.

## Finding the right channels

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

Changes to the wiring apply immediately while routing is on.

## Switching routing on and off

There are no Start and Stop buttons. Routing is a state: the switch at the top left
shows it and changes it.

The app comes back the way you left it. If routing was on when you last used it, the
app counts down a few seconds after it opens and then switches routing on. Switch it
off during the count to cancel.

It stays off, and says why next to the switch, in two cases:

- **The output plays out loud.** The output is a real one such as speakers or
  headphones, not a virtual cable. Sound would come out of it at once.
- **The output is not the one from last time.** Check that it is the one you want.

In both cases you switch routing on yourself.

In the other app, choose the recording end of the virtual cable as the input device.
The app shows its name below the output channels: **CABLE Output** for VB-CABLE,
**Channel Router** or **BlackHole 2ch** on macOS.

## Closing, quitting and leaving it running

Three things look like "stop", and they do different things:

- **Closing the window** hides it. Routing goes on. On Windows the app stays in the
  notification area, next to the clock, and a Windows notification says so the first
  time. On macOS it stays in the menu bar and leaves the Dock.
- **The switch** turns routing off. The app stays open.
- **Quit Channel Router**, at the bottom of the window, ends the app and routing with
  it. The icon in the notification area or the menu bar has the same command in its
  menu.

To open the window again, use the icon (click it on Windows; choose **Open Channel
Router** from its menu on macOS) or start Channel Router again.

Only one copy of the app runs. If you start it while it is already running, it asks
whether to close the running one and start again, or to keep it and show its window.
Two options answer in advance, for shortcuts and scripts: `--replace` closes the
running copy and starts, and `--exit-if-running` ends quietly.

If you unplug your audio device, the app shows **Waiting for the device** and starts
routing again by itself when the device is back.

Tick **Open at sign-in** to have the app start hidden in the notification area when
you sign in to Windows; on macOS the setting is called **Open at login** and the app
starts hidden in the menu bar. If routing was on when you last used it, it begins
right away. Then you never have to open the app before practicing.

## When the instrument and the computer audio are on different devices

Some interfaces appear on Windows as several 2-channel devices, for example
"Analog 1/2" and "Loopback 1/2". Choose the one with your instrument under **From**,
then click **Add a second device** and choose the one with the computer audio. The
inputs of the second device appear below the first, and you wire them the same way.

The two devices are lined up in time when routing starts. Devices that belong to the
same interface stay lined up. If you combine two separate pieces of hardware, the app
warns you: their clocks differ, so the timing between them slowly drifts.

## Several routes at once

**Add a route**, below the route, adds another one. Each route has its own switch,
devices, wires and block size, and they run side by side: for example the interface
to VB-CABLE for one browser app, and a microphone to a second virtual cable for
another. Two routes may use the same audio device.

With more than one route, tabs at the top of the window list them, and the window
shows one route at a time. Each tab has a dot, green while the route runs, amber while
it waits for a device and grey while it is off, and the route's delay or state; point
at a tab to see its devices. Click a tab to open the route, and **+** at the end of
the tabs to add one. The cross at the right of a route's line removes it. Routes keep
running while another tab is open. If two routes send to the same output, the app
warns you: the other app hears both mixed together.

## More than two output channels

A route shows as many channels on the right as its output device has, so a
multi-channel virtual device, such as BlackHole 16ch, can be fed on Ch 3 and on.
Wire them the same way. Each channel number has its own wire color; past six the
colors repeat, and the channel names tell them apart.

The channel count is the one the system gives the device. On Windows, set it in the
device's properties under **Settings → System → Sound** (for example the speaker
configuration of a multi-channel virtual cable). If you switch to an output with
fewer channels, the wires to the missing channels are removed. If an output has
fewer channels than the wires need, the missing channel names turn amber and the app
says what to do.

Browsers still hear only the first two channels of a device. Channels past Ch 2 are
for apps that record more.

## Reading the delay

While a route runs, its line shows the delay, for example **32 ms (15 ms here, 17 ms
in the devices)**:

- **here** is the time sound waits in Channel Router's buffer. **Block size** changes
  it.
- **in the devices** is the time the audio device and the output take to hand sound
  over, in blocks of their own.

Hover over the number for the details: the range over the last five seconds and the
block sizes. When two devices share no clock to compare, only the time in Channel
Router can be counted; the line then says **(only the time here)**. In every case the
app that records adds its own delay on top.

## Updates

With **Check for updates** ticked, the app asks GitHub once a day whether a newer
version has been published. It sends nothing about you or your setup; GitHub sees the
request like any visit to its site. Untick it to stop the checks. Clicking the version
number next to **Help** checks right away.

When a new version is out, a notice at the top of the window offers it, with a link to
what's new. **Not now** hides it until a newer version appears or the app starts again.
Only full releases are offered, never test versions.

**Update now** downloads the new version, checks it against the checksum GitHub
publishes with the release, and installs it:

- **Windows, installed with the installer or the install script:** the app closes, the
  installer runs on its own, and the app opens again. If routing was on, it picks up
  where it was.
- **macOS, installed with the installer:** the installer opens and asks for your
  password, as it did the first time. Channel Router closes while it installs; open it
  again afterwards.
- **macOS, the app alone (disk image or zip):** the app replaces itself where it is,
  closes and opens again.

A copy unpacked into some other folder cannot update itself. There the notice offers
**Download** instead, which opens the release page.

## Troubleshooting

**"A virtual audio cable is needed"**
No virtual cable was found. Install VB-CABLE (Windows) or BlackHole 2ch (macOS) as the
[setup guide](guide.md) describes, then press **I installed it** in the notice. The
app also looks for new devices by itself every few seconds.

**"Could not start: sample rates differ"**
Set the interface and the virtual cable to the same sample rate. The setup guide has
the steps for [Windows](guide.md#3-match-the-sample-rates) and
[macOS](guide.md#3-sample-rates).

**My interface shows only 2 channels in other apps but 3 here**
That is expected on Windows. Windows applies voice processing to devices it treats as
microphones, which hides channels and alters the sound. Channel Router bypasses it.
This is also why you should use the virtual cable in the browser, not the interface
directly.

**The browser hears nothing**
- Check that Channel Router says "Routing" and that the level bars next to **Ch 1** and **Ch 2** move.
- Check that the browser app is using the virtual cable's recording end (**CABLE
  Output** on Windows, **Channel Router** or **BlackHole 2ch** on macOS).
- Check that the browser has permission to use the microphone.

**The switch is off when I open the app**
The state line next to it says why. Either routing was off when you last used the app,
or the output changed, or the output plays out loud. Switch it on.

**My speakers went silent after installing VB-CABLE**
Windows made "CABLE Input" the default playback device. Change it back in
**Settings → System → Sound**.

**The instrument sounds delayed**
Routing adds a small delay of a few tens of milliseconds. Both channels are delayed by the same
amount, so measurements that compare the instrument with the computer audio are not
affected. Listen to your instrument through the interface's direct monitoring, not
through the browser.

The number next to **Routing** is that delay in milliseconds; see
[Reading the delay](#reading-the-delay). **Block size**, at the right of the route's
line, trades delay against dropouts: a smaller block means less delay. On
Windows the choice appears only when the virtual cable accepts more than one size;
VB-CABLE accepts 128 to 480 frames.

**Dropouts counter goes up**
A few at start are normal. If it keeps climbing, choose a larger **Block size**, close
other audio-heavy apps and check that both devices use the same sample rate.

**"Waiting for the device"**
The interface or the cable is unplugged, or could not be opened. The line below the
switch says why. Routing starts again by itself once the device is available.
