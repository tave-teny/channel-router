# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

Note: the schema has no desktop value. Channel Router is a desktop app for Windows and
macOS drawn with egui, so it does not use either system's native controls and looks
the same on both. `web` is recorded as the nearest fit: a pointer-and-keyboard window
with its own design language. It is not a website and has no mobile form.

## Users

Musicians who practice with browser tools. They plug a guitar, bass or similar
instrument into a USB audio interface and use web apps that listen to both the
instrument and the computer's audio. They are comfortable installing software but are
not audio engineers: terms like loopback, virtual cable, sample rate or WASAPI are new
to most of them. They open Channel Router because a web app could not hear their
instrument, and they want that fixed so they can get back to practicing.

## Product Purpose

Browsers hand a web app at most two input channels. Some audio interfaces, such as the
iRig HD X, move the instrument to channel 3 when loopback is on, so the browser never
receives it. Channel Router reads all channels of the interface and sends the chosen
ones to channels 1 and 2 of a virtual audio cable, which the browser can open.

Success is a user who sets it up once, sees their instrument on browser channel 1 and
computer audio on browser channel 2, and afterwards barely thinks about the app.

It exists as a free, open-source alternative to paid routing software, which most
users of free practice tools cannot be expected to buy.

## Positioning

A focused tool: it remaps an interface's inputs onto the channels of a virtual cable,
and shows that path plainly. Most people need one route to two browser channels, and
the window looks that way until more are added: several routes can run side by side,
and a multi-channel virtual device can be fed past Ch 2. It is not a mixer and has no
levels, effects or per-wire gain. It is used with YouTube Count-In and the web metronome, but
it is an independent tool with its own name and identity, and it works with any browser
app.

On Windows it reaches channels that other apps cannot see, by opening the device in
RAW mode and skipping the voice processing Windows applies to microphones.

## Operating Context

- The user has an audio interface with a loopback feature, switched on.
- A virtual audio cable must already be installed: VB-CABLE on Windows, BlackHole 2ch
  on macOS. Channel Router does not install one; it detects it and points to the
  official download.
- On macOS the app also has its own virtual device, "Channel Router" (`driver/`). It
  exists only while the app is open, the app prefers it over other virtual cables, and
  a checkbox turns it off. The macOS installer (.pkg) installs it with the app; the
  disk image and the zip carry the app alone and rely on BlackHole.
- Channel Router must be running and routing whenever the browser app needs the audio.
  It typically sits open beside the browser during a practice session.
- In the browser app the user selects the virtual cable's recording end, called
  "CABLE Output" for VB-CABLE.
- The interface and the virtual cable must use the same sample rate.
- Both channels travel together, so the timing between instrument and computer audio is
  preserved. This matters because the web apps measure timing between them.

## Capabilities and Constraints

Confirmed:

- Several routes, each with its own input devices, output, wiring, switch and block
  size, run at the same time. With more than one, tabs list them with their state and
  delay, and the window shows one route at a time. Two routes may share an input; two
  routes that send to the same output are mixed there, and the app says so.
- A route feeds as many output channels as its output device has (shown up to 16).
  Usually that is two: channel 1 for the instrument, channel 2 for computer audio.
  Each can be fed by one or more inputs; several inputs on one channel are averaged.
- Each running route shows its delay, split into the time spent in the app's buffer
  and the time spent in the devices, with the range over the last few seconds. Where
  the devices share no clock, only the buffer can be counted, and the app says so.
- Up to two input devices, for interfaces that appear as several devices. Devices of
  one interface stay in step; separate hardware drifts and the app says so.
- Per-input and per-output level meters, used to find which input carries what.
- Settings are remembered, including whether routing was on. Opened again, the app
  switches routing back on after a short visible countdown, unless the output is a
  real one or is not the one from last time; then the user switches it on.
- Routing is switched off and on with one switch. There are no Start and Stop buttons:
  opening the app is what starts routing.
- Only one copy of the app runs.
- The app stays in the notification area (Windows) or the menu bar (macOS) when its
  window is closed, comes back by itself after a device was unplugged, and can open
  hidden when the user signs in.
- A command-line tool, `channel-router-cli`, runs the same engine and adds diagnostics.
- The interface is English only. Documentation, code comments and commit messages are
  English.
- Windows 11 is tested with an iRig HD X and VB-CABLE. macOS 27 is tested with
  an iRig HD X, BlackHole 2ch and the app's own device.
- Builds are not code-signed or notarized.

Terminology used with users: "audio interface", "inputs" (In 1, In 2 ...), "virtual
cable", "browser channel" (Ch 1, Ch 2), "wire", "routing".

Undecided:

- Bundling the virtual cable driver in the installer.

## Brand Commitments

- Name: Channel Router. The word "Loopback" is not used as a product name, because it
  is another company's product name.
- Published under a separate identity (GitHub `tave-teny/channel-router`), not tied to
  the author's other projects.
- VB-CABLE must be credited with its origin (www.vb-cable.com) and the sentence
  "VB-CABLE is a donationware, all participations are welcome." wherever it is
  recommended. BlackHole is credited as free and open source.
- Not affiliated with VB-Audio, Existential Audio or IK Multimedia; never implied
  otherwise.

## Evidence on Hand

- A real screenshot of the app routing an iRig HD X to VB-CABLE: `docs/images/app.png`.
- Measured results on Windows 11 with an iRig HD X: three channels in RAW mode,
  loopback on inputs 1 and 2; a test tone sent through the interface arrives only on
  browser channel 2 after routing.
- No user testimonials, usage numbers or reviews exist. Do not invent any.
- No macOS screenshots or measurements exist yet.

## Product Principles

1. Show the path. The user should see where sound comes from and where it goes, in the
   order it flows, without learning routing vocabulary first.
2. Work with no decisions when possible. Detect the cable, pick the usual mapping, and
   leave the user one button to press.
3. Say the next step. Every state tells the user what to do next, including what to
   select in the browser, which happens outside this app.
4. Stay small. One job, remapping channels; extra routes and channels are there when
   needed and out of sight when not. Features that turn it into a mixer are declined.
5. Be honest about what is not ours. The virtual cable is someone else's work; credit
   it, link to it, and do not hide that it is required.

## Accessibility & Inclusion

No formal standard has been set. Known needs: text and controls readable in both light
and dark system themes, and connections that are distinguishable by more than color,
since wire colors alone carry the instrument and computer-audio distinction today.
