# Channel Router

Channel Router lets browser apps use an audio interface that has more than two input
channels. You pick which channels of the interface matter, and it sends them to a
virtual device that the browser can open. Several routes can run at once, and a
multi-channel virtual device can be fed past channel 2.

![Channel Router routing an iRig HD X to VB-CABLE](docs/images/app.png)

## The problem it solves

Browsers hand a web app at most two input channels. Some audio interfaces move the
instrument to channel 3 when their loopback feature is on. The iRig HD X is one
example: with loopback on, channels 1 and 2 carry the computer's audio and channel 3
carries the instrument. A browser never sees channel 3, so a web app that wants both
the instrument and the computer audio cannot get them.

Channel Router reads all channels of the interface and writes the ones you choose to
channels 1 and 2 of a virtual audio cable. In the browser you select the virtual
cable as the input device.

```
audio interface             Channel Router               virtual cable        browser
  Ch 1  loopback L  ─┐
  Ch 2  loopback R  ─┴─ averaged ──────────────────────►   Ch 2          ►    Ch 2
  Ch 3  instrument  ───────────────────────────────────►   Ch 1          ►    Ch 1
```

The instrument and the loopback come from the same device in the same buffer, so the
timing between the two channels is preserved.

## What you need

- A virtual audio cable. Channel Router does not create one; it uses one you install:
  - **Windows:** [VB-CABLE](https://vb-audio.com/Cable/) (www.vb-cable.com).
    VB-CABLE is a donationware, all participations are welcome.
  - **macOS:** [BlackHole 2ch](https://existential.audio/blackhole/), free and open
    source. Please consider supporting its author. The macOS installer brings the
    app's own virtual device instead, which is built on BlackHole; see
    [driver/README.md](driver/README.md).
- An audio interface with loopback switched on.

Channel Router is not affiliated with VB-Audio, Existential Audio or IK Multimedia.

## Install

See the [setup guide](docs/guide.md) for step-by-step instructions. Once it is
installed, [Using Channel Router](docs/using.md) explains the window and has the
troubleshooting.

**Windows:** download `channel-router-windows-x64-setup.exe` from the
[releases page](https://github.com/tave-teny/channel-router/releases) and run it. It
installs for your user account without administrator rights. If VB-CABLE is not
installed yet, the installer offers to download and install it for you; only that step
asks for administrator approval.

If you prefer no installer, download `channel-router-windows-x64.zip`, unpack it
anywhere and run `channel-router.exe`, or let a script do that for you in PowerShell:

```powershell
irm https://raw.githubusercontent.com/tave-teny/channel-router/main/install.ps1 | iex
```

With the zip or the script you install VB-CABLE yourself.

**macOS:** download `channel-router-macos.pkg` from the
[releases page](https://github.com/tave-teny/channel-router/releases) and open it. It
installs the app and its own virtual device, "Channel Router", which appears while the
app is open. Nothing else is needed. The installer asks for an administrator password
and restarts the audio service, so sound pauses for a moment.

If you prefer no installer, download `channel-router-macos.dmg`, open it and drag
**Channel Router** onto the **Applications** folder. That is the app alone: install
[BlackHole 2ch](https://existential.audio/blackhole/) yourself. A zip with the same app
is on the releases page too, and a script can download and install it for you in
Terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/tave-teny/channel-router/main/install.sh | sh
```

## Use

1. Open Channel Router.
2. Under **From**, choose your audio device. Under **To**, the virtual cable is
   picked automatically when one is installed.
3. Check the wires. Each wire runs from an input of the interface to browser
   channel 1 or 2. To change one, click an input and then a browser channel. The
   level bars show which input carries what while you play.
4. Switch routing on with the switch at the top left.
5. In the browser app, choose the virtual cable as the input device. For VB-CABLE
   this is called **CABLE Output**.

The app remembers your choices, including whether routing was on: the next time you
open it, routing switches itself on after a few seconds. It stays off if the output is
not the one from last time, or if the output is a real one such as speakers; then you
switch it on yourself. Changes to the wiring apply immediately while it is routing.

Closing the window keeps the app routing from the notification area on Windows and
from the menu bar on macOS; end it with **Quit Channel Router** in the window or on
its icon there. If the audio device is unplugged, routing resumes by itself when it is
back. **Open at sign-in** (**Open at login** on macOS) starts the app hidden when you
sign in.

[Using Channel Router](docs/using.md) has the details and the troubleshooting.

## Status

| Platform | State |
| --- | --- |
| Windows 11 | Tested with an iRig HD X and VB-CABLE. |
| macOS | Tested on macOS 27 with an iRig HD X, BlackHole 2ch and the app's own virtual device. |

Known limits:

- Up to two input devices. Devices that belong to one piece of hardware stay in step;
  two separate pieces of hardware drift apart over time, which matters for timing
  measurements.
- The interface and the virtual cable must use the same sample rate. On macOS the
  app switches the virtual cable to the interface's rate by itself.
- Clock drift between the interface and the virtual cable is handled by dropping a
  few old frames when the buffer fills, which can cause a rare click in long sessions.
- The Windows build is not code-signed, so SmartScreen warns on first run. The macOS
  build is signed and notarized.

## Why Windows shows fewer channels

Windows applies voice processing to capture devices it classifies as microphones.
For the iRig HD X this reduces three channels to two, makes both channels identical
and removes steady tones. Channel Router opens the device in WASAPI RAW mode, which
skips that processing and delivers the real channels. No ASIO driver is needed.

## Command line

`channel-router-cli` runs the same engine from a terminal and adds diagnostics.

```
channel-router-cli list
channel-router-cli probe --input "iRig HD X" --output "iRig HD X"
channel-router-cli run --input "iRig HD X" --output "CABLE Input" --ch1 3 --ch2 1+2
channel-router-cli lag --input "CABLE Output" --output "iRig HD X"
```

`run` takes `--input2` for a second input device; its channels are numbered after the
first device's. `--to OUT=IN` feeds a further output channel, for example `--to 3=4`
sends input 4 to output channel 3; repeat it for more. The latency it prints is split
into the time in the buffer and the time in the devices. To run several routes from
the command line, start `run` once per route. `lag` plays noise and reports the delay between channels 1 and 2 of
an input, to check that the two stay in step.

`probe` plays a quiet test tone on the left and then the right output channel and
reports which input channels it returns on. Use it to find the loopback channels of
an interface.

## Build from source

Install [Rust](https://rustup.rs/), then:

```
cargo build --release
```

The binaries are `target/release/channel-router` (the app) and
`target/release/channel-router-cli`.

## Code signing policy

**macOS.** From version 0.2.0 the app, its audio driver, the installer and the disk
image are signed with the maintainer's Apple Developer ID and notarized by Apple, so
macOS opens them without a warning.

**Windows.** Release files are not code-signed yet, so Windows warns when you first
run them. We plan to apply for free signing for open-source projects once the project
has releases in use; this section will name the signing service when that is in place.

- Release binaries are built from this repository by GitHub Actions, from the tagged
  commit. Nothing is added to them by hand.
- Committers, reviewers and release approvers:
  [tave-teny](https://github.com/tave-teny)

### Privacy

This program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it. The
Windows installer contacts VB-Audio's download server only if you choose to install
VB-CABLE.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
