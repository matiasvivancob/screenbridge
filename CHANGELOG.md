# Changelog

## Unreleased — Pointer while controlling the Mac

- The Mac checks that mouse acceleration stays off and waits for movement before confirming input. The PC adapts to changes in pointer speed. First strokes and drags still need testing on a real Mac.
- The Mac's input helper gets real-time priority, so the pointer should stay smooth while the Mac is busy. Takes effect after restarting the Mac. Still needs testing in real use.

## Unreleased — Native displays while sharing

- Experimental → Turn off the Mac's own displays keeps only ScreenBridge displays on while the PC shows a Mac desktop. Off by default. Recovery after a disconnect or crash still needs testing on a real Mac.
- Linux can bring back a lone GNOME laptop panel after sharing ends. KDE checks the virtual monitor is on before switching off other displays. Tested with simulated displays.

## 0.3.0-beta.10 (2026-12-25): updates that don't interrupt, machines that recover

- An update waits while the machine is sharing ("installs when you stop sharing"). Before, a new release restarted the
  app mid-session and sharing stayed off. Check for Updates still installs at once.
- A new version is installed only if it starts on that machine. A dropped download is retried the next hour instead of
  being given up on, and a dead connection no longer hangs the updater.
- A settings file that is locked, cut short or holds one unknown value no longer resets all settings. The original is
  kept as `*.bad`.
- Linux: keyboard, mouse and screen sharing keep retrying if their port or `/dev/uinput` isn't ready at login. One slow
  connection can't block the others.
- Linux: `linux/service.sh install` makes the service restart itself when a start hangs.
- PC: machines are found even if the discovery port was busy at start; a Linux screen comes back at once after a graphics
  driver restart; the keyboard and mouse survive Windows refusing a hook.
- Mac: wakes the screen and tries again when macOS refuses a virtual display; the log is kept under 5 MB.
- Every change is compiled and tested for Mac, Windows and Linux on GitHub, and testing releases are published from there.

## 0.3.0-beta.9 (2026-12-13): fixes from the security and robustness audit

- The PC's keyboard, mouse and clipboard go only to the Mac its screens are linked to, and follow that link when it
  moves or ends. The Mac's KVM accepts only that PC (no hardcoded fallback address) and drops it with the display link,
  including when the PC is removed from the menu.
- A computer that takes the Mac's displays, or a Linux machine's screen, over tells the previous one, which then stays
  off instead of reconnecting and taking it back (the "competing viewers" loop).
- A Linux machine asks in a dialog before a new computer may use its keyboard, mouse and screen; it no longer trusts the
  first one that connects. Computers already allowed keep working.
- Sharing with a Linux machine moves the keyboard and mouse there only once its picture shows.
- Linux machines are matched by id only: a reused IP or a shared name no longer moves the client choice, "screen off"
  or a hotkey to another machine.
- `kvm.log` no longer records clipboard contents when a send fails (only the message type, its size and the error).
- Settings → Layout: the "Mac address" field is gone (the keyboard and mouse follow the linked screens).

## Unreleased (branches `unified` + `kvm-pc`)

- **KVM:** the PC's mouse, keyboard, media keys and clipboard drive the Mac over TCP 47812 (replaces Synergy/KvmBridge),
  through a root HID helper and the Karabiner virtual HID driver, so Universal Control carries them on to an iPad.
- Jump from a PC edge straight to the iPad; the edge (screen and side, or off) is set in Settings → KVM → Layout.
  The Mac learns the iPad's edge and falls back to every free edge if a jump fails.
- Raw mouse input on the PC, Windows mouse profile applied on the Mac, adaptive move pacing for 125 Hz mice.
- Mouse features in the Mac app: per-device speed, scroll reverse, middle-drag scroll, gestures, Dock swipes.
- Stable display identity per PC monitor; Mac menu → Network to pin an interface.
- Linux (KDE/Wayland, Steam Deck): viewer for the Mac's displays, keyboard and mouse driven from the Mac
  (⌃⌥⌘K) or the PC (Ctrl+Shift+Alt+End), and an extra Deck monitor shown full screen on the Mac at the Mac's resolution.
- Diagnostics: mouse bench on both ends (docs/MOUSE.md).
- Video loss recovery: FEC parity rebuilds a lost packet without a keyframe; optional long-term references (Mac pref
  `enc.ltr`) answer a loss with a small refresh frame (docs/PROTOCOL.md "Loss recovery").

## 0.2.0 (2026-10-11)

- Optional cursor overlay (on by default on Windows): draw the Mac pointer over the latest video frame for lower pointer lag, switchable per viewer with F10.
- **AV1 and VP9** (software encode on the Mac with SVT-AV1 / libvpx, hardware decode on the PC), switchable live from the
  viewer menu and in Settings. See docs/CODECS.md for measurements and the PyroWave assessment.
- Background link: the PC stays connected to the Mac with no displays on; each display toggles individually from the
  tray menu or the Mac's menu bar. Reconnects after sleep/network loss and restores the displays that were on.
- Settings: connect automatically, and "On at connect" per display.
- Robustness (from an independent code review): deadlock between the Mac's main and encoder queues, SIGPIPE, socket
  teardown races, cancellable startup, encoder failures reported, bounded and source-filtered UDP reassembly,
  stall recovery, GPU reset recovery, no lost bytes on TCP read timeouts, pong deadline, no eviction of the active PC
  before approval, revoke disconnects, handshake timeout, tray recovery after Explorer restarts.
- Installer only stops its own copy; release script refuses stale artifacts; tests fail loudly.

## 0.1.0

First packaged build (internal; never published).

- Mac menu-bar app (`ScreenBridge.app`, universal, ad-hoc signed) and Windows tray app with installer.
- Automatic discovery of Macs on the LAN; one-time approval of a PC on the Mac.
- Configurable displays: count, size, monitor mapping, codec, bitrate, frame rate (Settings window).
- View-only fullscreen viewers with F11, F10 live menu and live statistics in the title bar.
- Hardware decode and Direct3D 11 presentation on the PC.
- Build, release and installer test scripts.
- Portable builds: `ScreenBridge-<version>-portable.zip` (Windows, settings in a `data` folder beside the exe) and
  `ScreenBridge-<version>-mac.zip`.
- The Windows exe links the C runtime statically, so it runs on a clean Windows without the Visual C++ Redistributable.

Earlier prototype work (command-line sender and viewer) is in the git history.
