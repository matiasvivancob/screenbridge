# Architecture

## Goal

Make a Windows PC's monitors behave like extra displays of a Mac, as cheaply and with as little latency as possible,
and drive the Mac (and an iPad beside it) with the PC's mouse and keyboard.

## Data path

```
Mac
  CGVirtualDisplay ─▶ ScreenCaptureKit (NV12, 60/120 fps) ─▶ VideoToolbox (HW H.264/HEVC)  ┐
                                                          └▶ SVT-AV1 / libvpx (CPU AV1/VP9) ┴▶ UDP chunks
                                                                                              │
PC                                                                                            ▼
  swapchain ◀─ D3D11 video processor ◀─ Media Foundation decoder (DXVA, GPU textures) ◀─ reassembly
  (flip model, tearing allowed)         NV12→BGRA + scale, no CPU copy
```

Per display, one UDP socket on each side and one thread on the PC that does receive → decode → present with no
queues in between: a frame is shown as soon as it is decoded.

## Mac (`mac/Sources`)

| File | Role |
|---|---|
| `main.swift` | `NSApplication` accessory app: status item, menu, approval alert, login item |
| `Agent.swift` | UDP announcements; TCP control server; `Session` per connected PC (approval, add/remove, watchdog); only an approved session becomes the active one |
| `Screen.swift` | One virtual display: create, capture, encode, packetize; applies the viewer's live settings |
| `CGVirtualDisplay.h` | Declarations of the private CoreGraphics classes, imported through the bridging header |
| `softenc.c/.h` | AV1 (SVT-AV1) and VP9 (libvpx) behind a 4-function C API; the libraries are `dlopen`ed from the app bundle |
| `KVM/KVM.swift` | KVM server (TCP 47812): sessions, lease, push-back to the PC, iPad trips, `MovePacer`; protocol in its header |
| `KVM/HID.swift`, `HIDHelper/main.cpp` | Client and root helper (`screenbridge-hid`) that turn KVM input into real HID reports |
| `KVM/Layout.swift`, `KVM/Clipboard.swift` | Display geometry and edges; clipboard sync |
| `KVM/MouseBench.swift`, `KVM/WindowsMouse.swift` | Mouse diagnostics; mapping of the PC's Windows mouse profile |
| `Mouse/*.swift` | Per-device speed, scroll reverse, middle-drag scroll, gestures, Dock swipes |

Decisions worth knowing:

- **Frame-counter timestamps.** `VTCompressionSessionEncodeFrame` gets evenly spaced PTS (`n/fps`), not capture times.
  With wall-clock PTS the low-latency encoder held most frames about 12 ms in a benchmark.
- **Encoder rebuilt on codec, fps, speed or rate-control change**; bitrate changes are applied in place.
- **Keyframe on demand.** The viewer asks (`K`) when it loses sync; a static screen produces no frames, so the last
  captured buffer is re-encoded to carry the keyframe.
- **Watchdog.** No message from the PC for 6 s ends the session and the virtual displays go away with the objects.
- **Virtual display identity** uses a serial hashed (FNV-1a) from the PC monitor's stable device path, so macOS remembers each monitor's arrangement whatever slot it uses (slot-based for PCs that send no key).
- **Minimized viewers** send `V0`; the Mac drops that display's capture to 1 fps and skips encoding until `V1`.
- **Latency probe.** Every frame is followed by a `0x03` packet with its capture/encode times; a PC that answers `T…`
  gets a per-second `latency display N` line in the Mac log (encode, network, PC reassembly/decode/present, end to end).
- **Pacing.** Video datagrams of all displays share one pacer at 95% of the Mac adapter's link speed (USB 10/100 dongle:
  95 Mbit/s), with 2 ms of queue allowed, so small frames never wait and keyframe bursts can't overflow the adapter.
  Video is marked as interactive video (DSCP AF41 + macOS service class) to go ahead of bulk uploads.
- **Inactive displays** (pointer away for 3 s) capture at 30 fps (pref `cap.inactive`, 0 = off); full rate returns within
  100 ms of the pointer coming back. Same encoder, no keyframe.
- **Still-picture refinement.** After 4+ frames of motion and 300 ms of stillness the last picture is encoded twice more
  (pref `enc.refine`), so a screen that stops after a scroll doesn't keep the coarse motion-quality frame forever.
- **Encoder:** no periodic keyframes, `MaxFrameDelayCount` 0 (pref `enc.delay0`), power efficiency off.
- **Loss recovery** (PROTOCOL.md): XOR parity after each frame for viewers that announce `X` (pref `net.fec`, one
  parity per 20 chunks) rebuilds one lost chunk per group with no round trip; optional VideoToolbox long-term references
  (pref `enc.ltr`, off) answer a viewer's `R` with a small refresh P-frame instead of a keyframe.

## PC (`windows/src`)

| File | Role |
|---|---|
| `main.rs` | Entry: tray (default), `--settings`, `--view PORT N` |
| `tray.rs` | Notification-area icon, menu, autostart, single instance, Explorer-restart recovery |
| `session.rs` | Mac discovery; the link thread: connect, hello, layout, per-display add/remove, ping/pong, reconnect and restore |
| `viewer.rs` | Window + render thread per display: reassembly, decode, present, F10/F11 handling, back-channel settings |
| `video.rs` | Media Foundation decoder wrapper and D3D11 video-processor/swapchain presenter |
| `settings.rs` | egui settings window (separate process, so the tray never loads a GUI toolkit) |
| `config.rs` | Config file, monitor enumeration, discovered Macs |
| `kvm.rs` | KVM: low-level mouse/keyboard hooks, raw input, edge crossing, iPad jump, clipboard, reconnect |

Decisions worth knowing:

- **The pointer travels separately** (optional, on by default). The Mac leaves it out of the captured video and a
  4 ms timer reads its position (`CGEvent(source: nil)`, no permission needed); a 50 ms watcher renders the system cursor
  (`NSCursor.currentSystem`) to premultiplied BGRA and sends it over TCP only when it changes. The viewer draws the sprite
  over the latest decoded picture with a tiny D3D11 pipeline (always visible: macOS hides the pointer while typing), so the pointer moves at the monitor's refresh rate with
  none of the capture/encode/decode delay. Position, hotspot and shape orientation were checked on real hardware
  (`tools/cursor_probe.swift`). Windows, text and anything that reacts to the pointer still go through the video path.
  While the PC drives the Mac, the viewers go further and draw the pointer where the PC's own moves put it, corrected
  by the Mac's reports, which say how many `m` lines they include (cursor state v2, `windows/src/pointer.rs`,
  PROTOCOL.md "Local predicted pointer"; kvm.json `local_cursor`).
- **GPU all the way.** The decoder outputs D3D11 textures; the video processor converts and scales them straight into the
  swapchain's back buffer. The CPU only touches compressed bytes.
- **The device is created on the adapter that drives the monitor**, so frames never cross GPUs.
- **One long-lived link, short-lived viewers.** Windows, the D3D device and the decoder exist only while a display is on;
  the idle cost is a socket and a 2-second ping.
- **Settings is a separate process** (`screenbridge.exe --settings`): the tray stays tiny and a UI crash can't stop a session.
- **Late/damaged frames are dropped, not waited for**: any gap marks the stream "needs keyframe" and requests one,
  after FEC parity (`windows/src/loss.rs`) failed to rebuild it; with LTR the request is `R` (refresh frame) first.
- **PC → Mac settings are replayed** whenever the sender's address changes, so a restarted Mac picks up the viewer's choices.

## KVM (keyboard, mouse, clipboard, iPad)

```
PC hooks ──▶ TCP 47812 ──▶ KVM.swift ──▶ MovePacer ──▶ HID helper ──▶ Karabiner virtual HID ──▶ macOS ──▶ Universal Control ──▶ iPad
```

- **The PC decides when to cross.** Low-level hooks watch the cursor; at the linked edge it sends `e f`, parks its own
  cursor and streams raw mouse counts (`m dx dy`), buttons, wheel and keys. Pushing back through the Mac's linked edge
  sends `x f` and the PC takes over again. A 3 s lease returns input to the Mac if the PC goes quiet.
- **Real HID on the Mac.** Events go to a root helper over a unix socket (it accepts only the console user's process
  signed as `com.matiasvivancob.screenbridge` by the helper's own team) and come out of the Karabiner DriverKit
  virtual keyboard/mouse, so macOS, apps and Universal Control treat them as hardware. `MovePacer` spreads each motion
  packet over the gap since the previous one (2 ms ticks), so 125 Hz input from the PC doesn't look jerky.
- **Same feel as on Windows.** The PC sends its Windows mouse profile (`P`) and the Mac sets its pointer gain from it.
- **iPad jump.** Pushing a chosen PC edge (`ipad_side`/`ipad_screen` in `kvm.json`) sends `E f`. The Mac warps to the
  edge where the iPad sits and pushes until Universal Control takes the pointer; `X` tells the PC when it comes back.
  The Mac learns the iPad's edge from Universal Control crossings (only edges with no display beyond them); if a trip
  fails on that edge it tries every other free edge and learns the one that works.
- **Clipboard** (optional): text, PNG and files up to 8 MB, as base64 in `t` lines. Contents are never logged.

## Protocol

[PROTOCOL.md](PROTOCOL.md). Four channels: UDP discovery broadcast, TCP JSON control, UDP video with a text back channel, TCP KVM lines.

## Security model

Convenience on a trusted LAN, not protection against a hostile one.

- A PC must be allowed once on the Mac (a dialog); the PC identifies itself with a random 128-bit id.
- The id and the video travel unencrypted. Someone on the LAN who sees the id can impersonate that PC; someone who can
  receive the video stream sees the Mac's extended displays.
- The Mac only captures its own virtual displays, never the built-in screen.

Ideas if this ever needs to leave a home network: derive a per-session key from a pairing code and encrypt the video
packets (the header is already fixed-size), and sign the control messages.

## Known limits and ideas

- Encoder latency (11–14 ms on an M1 Pro) dominates. Not reduced by codec, resolution, rate control, speed priority or a keep-warm frame.
  Not explained: synthetic frames encode in ~1.7 ms in a benchmark with the same settings.
- No audio.
- The KVM link is plain TCP, limited only to the configured PC address.
- Forward error correction: not needed on wired gigabit in testing; would help on Wi-Fi.
- Signing and notarization (Apple Developer ID, a Windows code-signing certificate) for friction-free installs.
