# ScreenBridge protocol (version 1)

Four channels, all on the local network. Nothing here is encrypted: use it on networks you trust.

| Channel | Transport | Direction | Port |
|---|---|---|---|
| Discovery | UDP broadcast | Mac and Linux machines → everyone | 47801 |
| Control | TCP, newline-delimited JSON | PC ⇄ Mac | 47800 (on the Mac) |
| Video + per-display settings | UDP | Mac → PC (and PC → Mac replies on the same socket) | PC listens on 47810 + display id |
| KVM: mouse, keyboard, clipboard, iPad | TCP, one text line per message | PC ⇄ Mac | 47812 (on the Mac) |

## Discovery
Every 2 seconds the Mac app broadcasts to `255.255.255.255:47801`:
```json
{"type":"announce","name":"Matías's MacBook Pro","port":47800,"version":1}
```
The PC lists every Mac it heard from in the last 10 seconds. Users can also type an IP address (other subnets, VPNs).

Linux machines (Steam Deck, Zorin) announce themselves the same way, with their own type so older PCs ignore them:
```json
{"type":"target","id":"<32 hex>","name":"steamdeck","offers":["input","screen"],"input":47812,"screen":47813,"version":1}
```
`input` is the KVM port (keyboard and mouse), `screen` the extra-monitor stream (TCP, H.264).

### Who may connect to a Linux machine
A sender may start its KVM or screen connection with `i <id>` (1–64 letters, digits or `-`). The first id a Linux
machine hears becomes its **seat** and is saved in `kvm.json`; other ids are refused until `"seat"` is deleted and
the app restarted. Senders without an id are accepted only from an IP in `kvm.json`'s `"hosts"`.

## Control (TCP 47800 on the Mac)
One JSON object per line, UTF-8, at most 1 MiB per line. The PC connects once and **keeps the link up** with
no displays on; displays are then turned on and off one at a time. One linked PC at a time: a second PC
replaces the first only after the Mac has approved it.

### PC → Mac
| Message | Meaning |
|---|---|
| `{"type":"hello","pc_id":"<32 hex>","pc_name":"MATIAS-PC","version":1}` | first message; `pc_id` is this PC's random identity |
| `{"type":"layout","displays":[{"id":0,"name":"Display 1 (PC monitor 2)","width":2560,"height":1440}]}` | the displays the PC offers; sent after `welcome` and whenever settings change. Lets the Mac menu list them. |
| `{"type":"add","display":{"id":0,"width":2560,"height":1440,"port":47810},"settings":{"codec":"h264|hevc|av1|vp9","mbps":30,"fps":60,"speed":false,"low_latency_rc":true}}` | turn display `id` on. The viewer is already listening on UDP `port`; the Mac streams to the TCP peer's address. `id` is 0–7. |
| `{"type":"remove","id":0}` | turn display `id` off |
| `{"type":"ping"}` | every 2 s |
| `{"type":"stop"}` | disconnect; the Mac removes everything |

### Mac → PC
| Message | Meaning |
|---|---|
| `{"type":"pending"}` | waiting for the user to click Allow on the Mac |
| `{"type":"welcome","name":"Matías's MacBook Pro"}` | approved; send `layout` |
| `{"type":"denied"}` | not allowed; the Mac then closes the connection |
| `{"type":"state","on":[0,1]}` | which displays exist on the Mac now, after every add/remove/failure. The PC closes a viewer whose display is missing (after a 3 s grace for an `add` in flight). |
| `{"type":"toggle","id":0,"on":true}` | the Mac user asked to turn display `id` on/off from the menu bar; the PC opens/closes the viewer and answers with `add`/`remove` |
| `{"type":"error","message":"..."}` | something failed (permission missing, capture or encoder failed); shown to the user |
| `{"type":"pong"}` | answer to every `ping` |
| `{"type":"bye"}` | the Mac user disconnected; the PC must not reconnect by itself |

### Rules
- The first `hello` from an unknown `pc_id` shows an Allow/Deny alert on the Mac. Allowed ids are remembered; removing one
  from the menu bar also disconnects that PC if it is linked. `pc_id` is a bearer secret: anyone who learns it on the LAN
  can impersonate that PC.
- A connection that has not said `hello` within 10 seconds is dropped, so it can't tie up the Mac.
- The Mac drops the PC if it hears nothing for 6 seconds; the PC drops the Mac after 8 seconds without any message.
  The PC then reconnects every few seconds and restores the displays that were on, unless the Mac said `bye` or the user disconnected.
- A display's identity on the Mac is its serial: FNV-1a of the PC monitor's `key` (stable device path, sent in `layout`/`add` with `label`, the EDID model name), product 0x1000. So each physical monitor keeps its arrangement whatever slot it uses. A PC that sends no `key` gets the old slot-based identity.

## Video (UDP)
One socket per display, Mac → `pc_ip:port`. Each datagram is a 9-byte header and a payload of at most 1200 bytes
(receivers ignore datagrams larger than 1509 bytes, and frames of more than 8192 chunks):

| Bytes | Field |
|---|---|
| 0–3 | frame id, u32 big-endian, +1 per frame |
| 4–5 | chunk index, u16 BE |
| 6–7 | chunk count, u16 BE (**0 = side-channel packet**, see "Side-channel packets" below) |
| 8 | flags: bit0 keyframe; bits 1–3 codec: 0 H.264, 1 HEVC, 2 AV1, 3 VP9 |

The payload is a chunk of one encoded frame: an Annex-B access unit for H.264/HEVC (keyframes carry SPS/PPS, plus VPS
for HEVC), one temporal unit of low-overhead OBUs for AV1, one frame (or superframe) for VP9. See [CODECS.md](CODECS.md).
The viewer accepts datagrams only from the Mac's address, abandons a frame that is not complete 100 ms after its first
chunk, and drops its whole backlog and resyncs on the next keyframe if handling a packet ever stalls for 80 ms.

The PC sends short ASCII messages back to the packet's source address (and repeats all of its current settings every 2 s,
because UDP has no acknowledgement):

| Message | Meaning |
|---|---|
| `K` | send a keyframe (decoder lost sync or the user chose Refresh) |
| `B<mbps>` | bitrate, 1–200 |
| `C264` / `C265` / `CAV1` / `CVP9` | codec |
| `F60` / `F120` | frame rate |
| `S0` / `S1` | prioritize encoding speed over quality |
| `L0` / `L1` | Apple low-latency rate control (the Mac pref `enc.llrc`, when set, wins) |
| `P0` / `P1` | cursor overlay off/on (below) |
| `V0` / `V1` | viewer minimized / restored: the Mac drops capture to 1 fps and stops encoding that display; on `V1` it sends a keyframe |

## Side-channel packets (Mac → PC, same UDP socket as the video)

A packet whose chunk count is 0 carries no video. The first payload byte is the kind:

| Kind | Payload after the kind byte |
|---|---|
| `0x01` status text | UTF-8, e.g. `Mac encode 1.8 ms (max 12.0)`; the viewer shows it in its title |
| `0x02` cursor state | 9 bytes, see below |

Receivers ignore unknown kinds.

## Cursor overlay (optional, chosen per viewer)

By default the Mac paints its pointer into the captured video, so the pointer has the full video latency.
With the overlay on, the Mac leaves the pointer out of the video and sends it separately; the PC draws it on top of
the latest video frame, at its own refresh rate, without waiting for a new video frame.

**Enabling.** The PC sends `P1` on the UDP back channel (and repeats it every 2 s with the other settings) to turn the
overlay on and `P0` to turn it off. A Mac that has never received `P1` keeps painting the pointer into the video.
On `P1` the Mac sets the stream's cursor capture off for that display and starts sending cursor state to it;
on `P0` it paints the pointer into the video again and stops.

**Cursor state** (UDP, kind `0x02`, 10 bytes in total including the kind byte, all integers big-endian):

| Byte | Field |
|---|---|
| 0 | kind = `0x02` |
| 1 | flags: bit0 = pointer visible (always set: macOS hides the pointer while typing, which on the PC looks like it vanished), bit1 = pointer is on *this* display |
| 2–3 | seq, u16, +1 per state packet sent on this display (wraps; receivers drop a packet older than the newest seen, by modular compare) |
| 4–5 | x, i16: pointer **hotspot** in this display's pixels (the stream's pixel grid), may be outside the display when bit1 is 0 |
| 6–7 | y, i16, same |
| 8–9 | shape id, u16: which `cursor_shape` image to draw |

The Mac sends state to every display that has the overlay on, whenever position, visibility or shape changes (at most
about 250 packets per second), plus a heartbeat every 250 ms while the pointer is on that display. When the pointer
leaves a display it sends three packets with bit1 = 0, a few milliseconds apart (UDP may drop one). The PC treats the
pointer as hidden if it has heard nothing for 1 second.

**Cursor shape** (TCP control channel, Mac → PC, reliable):

```json
{"type":"cursor_shape","id":7,"w":32,"h":32,"hx":4,"hy":4,"bgra":"<base64 of w*h*4 bytes>"}
```

`bgra` is premultiplied-alpha BGRA, row-major, top row first, at the display's scale (virtual displays are 1×), at most
128×128. `hx`,`hy` is the hotspot inside the image. `id` (u16) changes whenever the pointer image changes. The Mac sends
the current shape on `welcome` and again on every change. The PC keeps recent shapes by id and draws the one named in
the latest state; until the named shape has arrived it keeps drawing the previous one.

## KVM (TCP 47812 on the Mac)

The full, current list is the header comment of `mac/Sources/KVM/KVM.swift`. One `\n`-terminated line per message.
The Mac accepts connections only from its configured PC address (`kvm.pcAddress`) or the PC its display link has approved. Fractions are of the bounding box of all Mac displays.

| PC → Mac | Meaning |
|---|---|
| `e f [display x y]` | the PC cursor crossed onto the Mac at fraction `f` of the linked edge; input follows (input sent right after `e` is kept). With `display x y` (computer-switch hotkey) it lands on that ScreenBridge display at fraction `x,y` |
| `m dx dy`, `b n 0/1`, `w v h`, `k usage 0/1`, `C usage 0/1`, `r` | motion, button, wheel, key, consumer key, release all |
| `l` / `h` | the PC took input back / heartbeat (1 s; 3 s of silence ends the session) |
| `E f` | iPad jump: the PC pushed its configured iPad edge at fraction `f` |
| `P <json>` | the PC's Windows mouse profile (speed, precision curve, raw, gain) |
| `c edge a b clip [edgecont]`, `La id,x,y;...` | linked Mac edge and range, clipboard on/off, edge continuity on/off (5th token, `1` if omitted; `0` = the Mac ignores its own edge for returning); move Mac displays |
| `t <base64>` | clipboard: text, PNG or a `KVMFILES` container (up to 8 MB; at most 1000 files) |
| `R` | restart the Mac app |

| Mac → PC | Meaning |
|---|---|
| `x f` | pointer pushed back through the linked edge at `f`: return to the PC |
| `l` / `h` | session ended / heartbeat echo |
| `X` | the iPad trip ended (or failed) |
| `g x,y,w,h,id;...` | Mac displays, on connect and on change |
| `Li id edge f` | where the iPad is (learned from Universal Control) |
| `t <base64>` | clipboard |
| `R` | restart the PC app (Mac menu "Restart ScreenBridge (Mac and PC)") |

**Mac as host** (`mac/Sources/KVM/Host.swift` → `linux/src/kvm.rs`, the same port and lines with the Mac as sender): adds `W v h`, wheel in 1/120 notches. The Linux side ignores edges, clipboard, layout, mouse profile and iPad lines, and accepts only `hosts` in its `kvm.json`.

**PC to Linux** (`windows/src/kvm/net.rs` → `linux/src/kvm.rs`, the same port): the PC closes its Mac connection, connects to `deck`, sends `h` first and enters (`e 0.5`) when it is answered; it sends only `h`, `r`, `l`, `e 0.5` and raw input. `l` ends the session and the PC goes back to the Mac connection.

**Extra monitor** (TCP 47813 on the Linux machine, same `hosts`): the Mac connects, sends `s <width> <height> <points>` (wanted pixels and the width in points, which sets the scale; optional), then a line every second (3 s of silence ends it); it receives H.264 NAL units, each behind a 4-byte big-endian length, one NAL unit per picture (plus SPS/PPS).
