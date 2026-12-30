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
A sender may start its KVM or screen connection with `i <id>` (1–64 letters, digits or `-`). Only the **seat** (saved
in `kvm.json`) gets in. Any other id is refused, and the Linux machine asks the person at it, in a dialog, whether to
allow that computer (at most once per id every 5 minutes); allowing it makes it the seat, and its next try gets in.
Senders without an id are accepted only from an IP in `kvm.json`'s `"hosts"`.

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
| `{"type":"replaced","by":"name"}` | another approved computer (`by`) took the Mac's displays over; the PC must not reconnect by itself (it would take them back, and so on) |

### Rules
- The first `hello` from an unknown `pc_id` shows an Allow/Deny alert on the Mac. Allowed ids are remembered; removing one
  from the menu bar also disconnects that PC if it is linked. `pc_id` is a bearer secret: anyone who learns it on the LAN
  can impersonate that PC.
- A connection that has not said `hello` within 10 seconds is dropped, so it can't tie up the Mac.
- The Mac drops the PC if it hears nothing for 6 seconds; the PC drops the Mac after 8 seconds without any message.
  The PC then reconnects every few seconds and restores the displays that were on, unless the Mac said `bye` or `replaced`, or the user disconnected.
- A display's identity on the Mac is its serial: FNV-1a of the PC monitor's `key` (stable device path, sent in `layout`/`add` with `label`, the EDID model name), product 0x1000. So each physical monitor keeps its arrangement whatever slot it uses. A PC that sends no `key` gets the old slot-based identity.

## Video (UDP)
One socket per display, Mac → `pc_ip:port`. Each datagram is a 9-byte header and a payload of at most 1400 bytes
(1200 before 2026-12; every chunk of a frame but the last has the same size, receivers take it from the first one;
receivers ignore datagrams larger than 1509 bytes, and frames of more than 8192 chunks):

| Bytes | Field |
|---|---|
| 0–3 | frame id, u32 big-endian, +1 per frame |
| 4–5 | chunk index, u16 BE |
| 6–7 | chunk count, u16 BE (**0 = side-channel packet**, see "Side-channel packets" below) |
| 8 | flags: bit0 keyframe; bits 1–3 codec: 0 H.264, 1 HEVC, 2 AV1, 3 VP9; bit4 LTR frame (acknowledge it), bit5 LTR refresh (see "Loss recovery"; only sent to viewers that announced `X` bit 1, older receivers ignore bits 4–7) |

The payload is a chunk of one encoded frame: an Annex-B access unit for H.264/HEVC (keyframes carry SPS/PPS, plus VPS
for HEVC), one temporal unit of low-overhead OBUs for AV1, one frame (or superframe) for VP9. See [CODECS.md](CODECS.md).
The viewer accepts datagrams only from the Mac's address, abandons a frame that has received no new chunk for 100 ms,
and drops its whole backlog and resyncs on the next keyframe if handling a packet ever stalls for 80 ms.

The PC sends short ASCII messages back to the packet's source address (and repeats all of its current settings every 2 s,
because UDP has no acknowledgement):

| Message | Meaning |
|---|---|
| `K` | send a keyframe (decoder lost sync or the user chose Refresh). Repeated after 200 ms, 400 ms, then every 800 ms while none arrives; never while a keyframe is still arriving |
| `R<frame_id>` | lost something, but the decoder holds acknowledged long-term references: send an LTR refresh (Mac without LTR on that display: a keyframe). Same timing as `K`; the first two requests after a loss are `R`, then `K` |
| `A<frame_id>` | the decoder took frame `frame_id`, which had flags bit4 (LTR frame) |
| `X<bits>` | what this viewer supports, repeated with the settings: bit0 FEC parity (kind `0x04`), bit1 LTR acks and refresh, bit2 cursor state v2 (kind `0x05`, "Local predicted pointer"). PC sends `X7` (`X3` with kvm.json `local_cursor` false), Linux `X3` |
| `T<frame_id> <t_capture_us> <t_encoded_us> <rx_us> <dec_us> <pres_us>` | latency probe reply, below |
| `B<mbps>` | bitrate, 1–200 |
| `C264` / `C265` / `CAV1` / `CVP9` | codec |
| `F60` / `F120` | frame rate |
| `S0` / `S1` | prioritize encoding speed over quality |
| `L0` / `L1` | Apple low-latency rate control (the Mac pref `enc.llrc`, when set, wins) |
| `P0` / `P1` | cursor overlay off/on (below) |
| `V0` / `V1` | viewer minimized / restored: the Mac drops capture to 1 fps and stops encoding that display; on `V1` it sends a keyframe |
| `E<key>=<value>` / `E<key>=` | experimental setting (below); empty value = drop the PC's value |

The Mac marks video datagrams DSCP AF41 (`IP_TOS` 0x88) and macOS service class "interactive video", and paces them
at 95% of its adapter's link speed (pref `net.pace` in Mbit/s, 0 = off) so a keyframe burst can't overflow the adapter.

**Latency probe reply (`T`).** For a frame whose kind-`0x03` side-channel packet arrived (same frame id), once that
frame has also been presented, the viewer sends once, in decimal ASCII: the frame id, the Mac's two times echoed
unchanged, then PC microseconds counted from when the viewer read that frame's first chunk to: its last chunk (`rx`),
the decoded picture being available (`dec`), Present() returning (`pres`). So `rx ≤ dec ≤ pres`. The reply goes out
right after whichever of present and the `0x03` packet comes later (the viewer reads packets on the thread that decodes
and presents, so normally right after the `0x03`). Frames dropped, never decoded or older than ~1 s get no reply;
a Mac that never sends `0x03` gets none. Linux viewers answer too (`pres` = SDL_RenderPresent returned).

**Experimental settings (`E`).** The PC's settings window has an Experimental page (config.json `experimental`, key →
value, absent = default). With the other settings, every viewer sends one message per key it knows: `E<key>=<value>`
(decimal; on/off as `1`/`0`) when the user set it, `E<key>=` when it is at its default. No reset message is needed: the
PC always lists every key. The Mac (`Exp`, `mac/Sources/Display/Experimental.swift`) keeps the PC's values in memory
until the PC link ends; a PC value wins over the Mac pref of the same name (`defaults write`), which wins over the
built-in default. Unknown keys and values outside the range are ignored; the Mac logs `experimental: key=value (from PC)`
once per change. Old Macs ignore `E`. Each message is under 64 bytes.

| Key | Values | Default | Applies |
|---|---|---|---|
| `enc.ltr` | 0/1 | 0 | at the next `X` (≤ 2 s; encoder restart) |
| `enc.sendq` | 0/1 | 1 | encoder restart within 100 ms |
| `enc.color` | 0/1 | 1 | capture colour change and encoder restart within 100 ms |
| `enc.refine` | 0–4 (PC offers 0–2) | 1 | next tick |
| `enc.refine.yield` | 0/1 | 1 | next tick |
| `cap.away` | 0–60000 ms | 500 | next tick |
| `cap.inactive` | 0–120 fps | 30 | next tick |
| `net.fec` | 0–1000 chunks per parity | 20 | at the next `X` |
| `enc.llrc` | 0/1 | none (the viewer's `L`) | at the next `L` (encoder restart) |
| `display.native_off` | 0/1 | 0 | after a visible viewer presents a frame (`T`) |

Only an explicit `Edisplay.native_off=1` from the PC can turn the Mac's own displays off. The Mac ignores local
overrides for this key. `Edisplay.native_off=` or `0` restores them. At least one active, unmirrored ScreenBridge
display must have a viewer that sent `T` since opening or resuming (`V1`). Minimizing it (`V0`) clears that proof.
The Mac checks once a second and on display removal. Both the viewer's repeated request and the link's TCP
`ping` expire after 6 s, so a static desktop needs no extra frames.

The page also holds "Local predicted pointer", which is PC-only and stays in `kvm.json` `local_cursor` (on by default).

## Side-channel packets (Mac → PC, same UDP socket as the video)

A packet whose chunk count is 0 carries no video. The first payload byte is the kind:

| Kind | Payload after the kind byte |
|---|---|
| `0x01` status text | UTF-8, e.g. `Mac encode 1.8 ms (max 12.0)`; the viewer shows it in its title |
| `0x02` cursor state | 9 bytes, see below |
| `0x03` latency probe | 16 bytes: `t_capture_us` u64 BE, `t_encoded_us` u64 BE |
| `0x04` FEC parity | see "Loss recovery" |
| `0x05` cursor state v2 | 29 bytes, see "Local predicted pointer"; sent instead of `0x02` to viewers that announced `X` bit2 |

Receivers ignore unknown kinds.

## Latency probe

After the last chunk of every encoded frame the Mac sends a side-channel packet with that frame's id in the header
(chunk count 0) and kind `0x03`: `t_capture_us` (when ScreenCaptureKit handed the Mac the picture; for a re-encoded
picture, e.g. a requested keyframe, when it was re-submitted) and `t_encoded_us` (when the encoder returned the frame),
both on the Mac's monotonic clock (`CLOCK_UPTIME_RAW`) in microseconds. Payload 17 bytes with the kind byte.

A PC that supports it answers on the back channel, in ASCII decimal:

```
T<frame_id> <t_capture_us> <t_encoded_us> <rx_us> <dec_us> <pres_us>
```

The first three are echoed. `rx_us`, `dec_us`, `pres_us` are PC-local microseconds from the arrival of that frame's
first chunk to: last chunk arrived, decode finished, `Present()` returned. A frame that was never presented gets no reply.
The PC needs no clock sync: the Mac only subtracts its own times.

On the Mac (`now` = arrival of the reply):

- `back = now − t_encoded − pres_us`: both network legs plus the send/receive wake-ups (and any wait in the Mac's pacer).
  `net = back / 2` assumes both legs are equal.
- end to end (capture to `Present()`) `= (t_encoded − t_capture) + back / 2 + pres_us`. Not counted: the compositor's
  wait for the virtual display's next refresh before capture (`cap` below, when macOS reports it) and the PC monitor's scan-out.

Once a second per display, while frames flow, the Mac log gets:

```
latency display 1: 59.8 fps 412 KB/s (3.3 Mbit/s) key 0 refine 0 same 0 drop 0 ltr 0 req K0/R0 fec 4.8% | cap 60 0.2/0.4/0.9 | enc 60 7.1/8.0/9.8 | send 60 0.3/0.6/1.2 | net 58 0.8/1.1/2.0 | back 58 1.6/2.2/4.0 | rx 58 0.9/3.0/8.1 | dec 58 0.3/0.4/0.6 | pres 58 0.1/0.2/0.4 | e2e 58 9.5/12.0/18.3 | area% 60 1.2/30.0/100.0 (n p50/p95/max ms)
```

`key`/`refine`: keyframes and still-picture refinements sent; `same`: captured frames that macOS reported as unchanged;
`drop`: datagrams the Mac gave up on (adapter queue full); `ltr`: LTR refresh frames sent (instead of keyframes);
`req K/R`: keyframe and refresh requests from the viewer; `fec`: parity share of the bytes sent. Each timing is count, p50/p95/max in ms: `cap` compositor
frame time → capture callback, `enc` capture callback → encoder output (entry of VideoToolbox's output callback), `send` encoder output → the
frame's last datagram handed to the socket (Mac pref `enc.sendq` on: includes the wait on the display's send queue),
`net`/`back` as above (`back` also holds the probe's own wait behind the frame on the Mac), `rx` first → last chunk
on the PC (≈ frame size ÷ link speed: about 8 ms per 100 KB on 100 Mbit/s), `dec` = `dec_us − rx_us`,
`pres` = `pres_us − dec_us`, `e2e` end to end. `area%` is the changed part of the screen per captured frame (from
ScreenCaptureKit's dirty rectangles, not a time). With an older PC only the Mac-side columns appear.

## Loss recovery

Without it, one lost chunk loses the frame, the viewer needs a keyframe (`K`), and a 200–400 KB keyframe takes
16–32 ms on the Mac's 100 Mbit/s link. Two optional layers, each turned on by the viewer's `X<bits>`; a Mac that never
hears `X` (an old viewer) sends neither, and an old Mac ignores `X`, `A` and `R`.

**FEC parity (`X` bit0; Mac pref `net.fec`, default 20 = one parity per 20 chunks, 0 = off).** A frame of `count`
chunks gets `groups = clamp(ceil(count / net.fec), 1, count)` parity packets. Chunk `i` belongs to group `i % groups`
(interleaved, so a burst of up to `groups` consecutive lost chunks is still one per group). Parity of a group = XOR of
its chunks, each zero-padded to the group's longest member (a full chunk, unless the group's only member is the
frame's last chunk). The Mac sends them after the frame's last chunk, before the `0x03` probe, as side-channel packets
(header: the frame's id, chunk index 0, chunk count 0, flags 0) with this payload (integers big-endian):

| Bytes | Field |
|---|---|
| 0 | kind `0x04` |
| 1 | the frame's header flags (so a frame whose only chunk was lost can still be rebuilt) |
| 2–3 | `count`, chunks in the frame |
| 4–5 | `groups` |
| 6–7 | this packet's group |
| 8–9 | chunk size (every chunk but the last) |
| 10–13 | frame size in bytes |
| 14… | parity |

The viewer rebuilds a group's chunk when exactly one is missing and its parity is there (in any arrival order).
Overhead: about 1/`net.fec` of the bytes plus one packet per small frame. It costs no round trip; two losses in one
group still end in `R`/`K`. Reference code: `windows/src/loss.rs` (`encode`, `Parity::recover`), Swift `FECEncoder`
in `mac/Sources/Display/Screen.swift`, independent check `tools/fec/vector.py`. Shared test vector: frame byte
`i = (i*31+7) & 0xff`, 5000 bytes, chunk 1400, `net.fec` 2, flags `0x03` → 2 packets of 1414 bytes, headers
`04 03 0004 0002 0000 0578 00001388` and `…0001…`, FNV-1a 32 of each whole payload `0xd7309f94`, `0x7e511493`. The Mac
checks it once at the first `X` (log `video: FEC self-test passed`) and sends no parity if its own code disagrees.

**Long-term references (`X` bit1; Mac pref `enc.ltr`, default off).** VideoToolbox's LTR exists only in Apple's
low-latency encoder (WWDC21 session 10158), so `enc.ltr` also turns on low-latency rate control for that display.
The encoder marks some frames as long-term references (`kVTSampleAttachmentKey_RequireLTRAcknowledgementToken`); the Mac
sets flags bit4 on them. The viewer sends `A<id>` for each such frame it decoded; the Mac hands that frame's token to the
encoder (`kVTEncodeFrameOptionKey_AcknowledgedLTRTokens`) with the next frame. After a loss a viewer whose decoder holds
an acknowledged frame (none after a decoder error, a new decoder or a keyframe until the next `A`) sends `R<id>`; the
Mac encodes the next frame (or re-encodes the last picture) with `kVTEncodeFrameOptionKey_ForceLTRRefresh`: a P-frame
that references only acknowledged pictures, sent with flags bit5. If the encoder has nothing acknowledged it makes a
keyframe instead. A viewer waiting after a loss decodes a bit5 frame as if it were a keyframe (without flushing the
decoder: the frames in between were never given to it), unless the user asked for a refresh (always `K`). After two
`R` without a refresh frame it falls back to `K`.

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

## Local predicted pointer (cursor state v2)

With the overlay on, the pointer still waits for: PC → TCP → Mac `MovePacer` (2–8 ms) → HID helper → macOS → the
4 ms position timer → UDP → the next present. While the PC drives the Mac it instead draws the pointer where its own
moves put it, and the Mac's reports only correct it.

**Move numbering (no change on the KVM wire).** Both ends count the `m` lines of the current KVM connection from 1:
the PC each line it wrote, the Mac each line it read (also lines it dropped, e.g. outside a session). TCP keeps them
in step; a new connection starts both at 0.

**Kind `0x05`** (only to viewers that sent `X` with bit2; integers big-endian; 30 bytes with the kind byte):

| Bytes | Field |
|---|---|
| 0 | kind `0x05` |
| 1 | flags: bit0 visible, bit1 on *this* display (as `0x02`), bit2 **driven**: the PC drives the Mac pointer (KVM session, no iPad trip or Universal Control). Wait for the entry warp to move the pointer, at most 12 ms |
| 2–9 | seq, x, y, shape: as `0x02` |
| 10–13 | moves, u32: last `m` line accounted for in the sampled position. Through beta.10 the Mac counted on read |
| 14–17 | pending x, y, i16 each, 1/16 Mac point: add to x,y (in points) before replaying later moves. Subtracts the visible part of an unfinished line. Older Macs add their pacer backlog instead |
| 18–19 | gain, u16: the Mac's estimate of Mac points per PC count, ×1024 (`kvm.gain` × macOS's linear scaling) |
| 20–23 | this display's origin, i16 x, y: Mac global points (as in `g`) |
| 24–27 | this display's size, u16 w, h: Mac points |
| 28–29 | scale, u16: stream pixels per point ×256 |

The Mac tracks each step sent to the helper. It samples the pointer and its count together every 4 ms while driven.
Move and drag events help identify which steps landed. The sampled displacement can also match several steps at
once if events were merged or missed. When sliding along an edge without events, the moving axis can identify
the step if the other axis fell short. Only the last step completes a line. Cancelled and zero moves follow any
earlier steps. Each step expires after 12 ms so a pinned pointer or missing event cannot block the queue. A very
late move can still cause a correction. While driven, all displays get a heartbeat every 250 ms.

**PC.** predicted = clamp(report + pending + gain × correction × each move numbered after `moves`), in Mac global
points, applying the moves one at a time and keeping the point on the Mac's displays (the `g` rects) like macOS does.
Each viewer draws the sprite if the prediction lies on its display, so the pointer changes viewer as soon as it
crosses. A report about moves the PC hasn't sent (another connection) or older than the PC's last report is ignored.
A correction under 24 points is blended in over ~10 ms. Larger ones (the Mac's own mouse, a warp) jump. The PC
uses the reported gain until travel differs by more than rounding can explain. Then it fits a local line through
nearby move lengths (0.5–2× correction). Both samples, before and after adding pending motion, must be at least
two points inside the same display. A beta.10 count that advances without
movement or pending motion gets up to 12 ms to catch up away from edges. Not driven, no
report for 600 ms, or KVM not on the Mac: no prediction, the viewer draws the Mac's position as before. An old Mac
ignores bit2 and keeps sending `0x02`: nothing changes.

## KVM (TCP 47812 on the Mac)

The full, current list is the header comment of `mac/Sources/KVM/KVM.swift`. One `\n`-terminated line per message.
The Mac accepts connections only from the PC its display link has approved, and closes that connection when the display link ends (disconnected, replaced, or the PC removed from the menu). The PC connects only to the Mac its display link is approved by, and reconnects when that changes, so input and clipboard always go to the Mac on screen. Fractions are of the bounding box of all Mac displays.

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

**Extra monitor** (TCP 47813 on the Linux machine, same `hosts`): the Mac connects, sends `s <width> <height> <points>` (wanted pixels and the width in points, which sets the scale; optional), then a line every second (3 s of silence ends it); it receives H.264 NAL units, each behind a 4-byte big-endian length, one NAL unit per picture (plus SPS/PPS). The newest viewer wins; a viewer that lost the screen to another computer and connects again within 10 s gets `FF FF FF FF` instead of a stream, once, and must not reconnect by itself.
