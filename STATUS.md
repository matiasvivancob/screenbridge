# STATUS.md

Last updated: 2026-12-10. Update this whenever state changes.

## 2026-12-11: Mac encode latency (worktree `wt-encode`, uncommitted; PC/Linux type-checked, Swift not compiled, nothing run)
- Why: real use (M1 Pro, 3 displays, HEVC, speed priority) measured `enc` p50 10.8-12.8 / p95 15-17 ms, ~85% of capture→present; vtbench alone gets 1440p to ~8.5 ms.
- Send queue (pref `enc.sendq`, default on): the VideoToolbox output callback stamps `t_encoded` and hands the sample buffer to a serial per-display queue; Annex-B copy, packetizing, FEC, pacer and probe run there. New `send` column in `latency display N` (encoder output → last datagram handed to the socket, queue wait included); `back`/`net` now also hold that wait.
- Colour (pref `enc.color`, default on): capture asks ScreenCaptureKit for sRGB + BT.709 matrix (what the PC viewer's video processor assumes), and the encoder gets ColorPrimaries/TransferFunction/YCbCrMatrix copied from capture's buffer tags (first frame, then every 300th). Log: `display N: capture 420v WxH, IOSurface yes, colour …; encoder tagged to match`. Buffers already go in straight (IOSurface, no copy).
- Refinement: `enc.refine` is now a count (default 1, was 2; old bool true = 1, false = 0); `enc.refine.yield` (default on) holds a refinement for up to 1 s while another display is encoding motion.
- Inactive cap: `cap.away` (ms, default 500, was a fixed 3 s) before a display the pointer left drops to `cap.inactive` fps.
- 120 fps: code path checked (viewer `F120` → virtual display mode, SCK interval, ExpectedFrameRate, PTS timescale); nothing found broken. New log `display N: mode WxH at R Hz (asked F)` 1 s after each mode change shows whether macOS really runs 120 Hz. PC: fps 0 = "Auto" (global radio and per-display menu): 120 on a monitor refreshing at ≥119 Hz, else 60 (`config::resolve_fps`, `refresh_hz`); default unchanged (60).
- Slices: VideoToolbox has no sub-frame/slice output (one callback per whole frame); `MaxH264SliceBytes` only splits the bitstream. Nothing to implement.
- Expected (estimates, unmeasured): send queue −0.3 ms p50 and up to −2..5 ms p95 on frames that follow a keyframe/refine; colour 0 to −4 ms p50 if capture's tags differed (the log line tells); refine/yield mainly fewer 40 Mbit/s peaks and max spikes; `cap.away` helps the active display's p95 only while side displays animate.

## 2026-12-11: stale machines cleanup (0.3.0-beta.6)
- Found on the PC: machines.json had 11 "Brellias-Server" ids (old builds gave the server a new id per start; since beta.3 it is stable, from /etc/machine-id) and kvm.json had the Deck twice (`""` id with the hotkey from the old `deck` setting, plus "bazzite" with the real id) and the server pinned to an old id. The PC was still running the D:\sb-flow test build (0.3.0-beta.2-dev), which predates the beta.3 merge.
- `config::fix_targets` (called from `merge_machines` on every announcement): kvm.json entries follow renamed ids, an id-less entry takes the id of the machine heard at its IP, names/addresses follow machines.json, one entry per id (an empty hotkey takes the duplicate's). Test `fix_targets_folds_old_deck_and_renames`.

## 2026-12-11: local predicted pointer (worktree `wt-local-cursor`, uncommitted; Rust type-checked and tested, Swift not compiled, nothing run)
- Why: with the PC driving the Mac, the pointer on the PC monitors waited for PC → TCP → `MovePacer` (2–8 ms) → HID → macOS → 4 ms timer → UDP → present: an estimated 10–25 ms, the lag users feel most.
- Now (both ends new, overlay on, kvm.json `local_cursor` true by default): the viewer announces `X7`; the Mac sends cursor state v2 (kind `0x05`) with the number of `m` lines it had read, its pacer backlog, its gain and the display's place. The PC draws the pointer at report + backlog + its own later moves (clamped to the Mac's displays, one move at a time), on whichever viewer that lands; each `m` the PC writes pokes the viewers (1-byte localhost UDP) so they present at once (pointer-only presents still `DO_NOT_WAIT`). No change on the KVM wire: both ends count `m` lines per connection.
- Stops (back to the Mac's reported position) when not driving the Mac, on the iPad / Universal Control or an iPad trip (`driven` flag), with an old Mac, or with `local_cursor` false. Shape and always-visible behaviour unchanged.
- Measure: `bench.txt` adds a `cursor,` row per second: `time_ms,acked,lag_p50,p95,max` (ms from sending a move to the report that includes it = the lag prediction hides), `jump_p50,p95,max` (prediction error in points when a report lands; rubber-banding shows here), `corr0..3` (learned gain correction per speed bucket). Mac log: `display N: cursor state v2 (PC predicts the pointer)`.
- Code: `windows/src/pointer.rs` (std only, 10 tests), `kvm/mod.rs` (`MOVES`, `PREDICT`, `predicted`, `cursor_report`, `cursor_bench`), `kvm/net.rs` (move log per connection, wakeups), `viewer.rs`; Mac `KVM/KVM.swift` (`PointerAck`, counting, pacer backlog), `Display/Cursor.swift` (`0x05`), `Display/Screen.swift` (`X` bit2), `KVM/WindowsMouse.swift` (scale).
- Expected (estimate, unmeasured): the pointer on the PC monitors follows the hand within ~1–3 ms of the PC sending a move plus one present, instead of ~10–25 ms. Risk: if the Mac's points-per-count estimate is off (macOS linear scaling), small corrections until the learner settles.

## 2026-12-10: first real numbers (beta.4 on the Mac) and 0.3.0-beta.5
- Mac log after the beta.4 update: `video: adapter 1000 Mbit/s, pacing at 950 Mbit/s`: the Mac is on a gigabit link now, so the 100 Mbit dongle notes are stale. `MaxFrameDelayCount` is rejected (-12900) on all displays, so `enc.delay0` does nothing.
- Production encode p50 6.8-7.0 ms, p95 7.2-12.2 ms (display 1, ~29 fps). Capture lag p95 spikes (95-843 ms) seen right after the update restart and at session end; not yet seen during normal use.
- tools/vtbench on the M1 Pro (app running, not streaming): speed priority (`PrioritizeEncodingSpeedOverQuality`) is accepted with LLRC off and cuts encode p50 ~3.5 ms, p95 4-10 ms, for ~50% more bytes; LLRC is slower and serialises 3 sessions badly (1080p p50 ~100 ms); BGRA input +3.5 ms vs 420v; colour-tag mismatch +4 ms; slow output callback or CPU load blow up p95; first frame after 1 s idle +2.3 ms; wall/slot PTS after a pause adds 30-90 ms with frame-count PTS fine.
- beta.5: speed priority on by default (Mac pref `enc.speed`, overrides the viewer's `S`), FEC + optional LTR (above), FECEncoder compile fix.

## 2026-12-10: video loss recovery: FEC parity + optional LTR (worktree `wt-loss-recovery`, uncommitted; Rust type-checked and tested, Swift not compiled, nothing run)
- Why: a lost chunk cost a keyframe (200-400 KB, 16-32 ms on the 100 Mbit dongle), the main stutter cascade.
- FEC (on by default once both ends have it): the viewer (PC and Linux) announces `X3` with its settings; the Mac then sends XOR parity (side-channel kind `0x04`) after each frame, one per 20 chunks, interleaved (pref `net.fec`, 0 = off). The viewer rebuilds one lost chunk per group with no round trip. Old viewers never send `X`, so they get no parity; old Macs ignore `X`/`A`/`R`. Swift checks a shared test vector at the first `X` (log `video: FEC self-test passed`) and sends no parity if it fails.
- LTR (off; Mac pref `enc.ltr` = true): low-latency encoder + `kVTCompressionPropertyKey_EnableLTR`. LTR frames carry flags bit4; the viewer answers `A<id>`, the Mac passes those tokens back to the encoder. After a loss the viewer sends `R<id>` (twice, then `K`); the Mac forces an LTR refresh (flags bit5), a P-frame the viewer decodes after the gap. Needs low-latency rate control, which measured ~2.5 ms slower encode (2026-11-15), and is unverified with Media Foundation's HEVC decoder.
- Stats: Mac `latency display N` line adds `ltr N req K../R.. fec x%`; PC `bench.csv` `video,` rows add `fec_recovered,ltr_refreshes,ltr_requests` (at the end); PC/Linux title shows "N repaired, N refreshed".
- Code: `windows/src/loss.rs` (shared with Linux; 5 tests), `viewer.rs` (Windows `FrameBuffer::add_parity`, Linux `Frame::add_parity`), `mac/Sources/Display/Screen.swift` (`FECEncoder`, `requestRefresh`, LTR tokens). `tools/fec/vector.py` = independent test vector.

## 2026-12-10: VideoToolbox latency benchmark `tools/vtbench/` (written in a Linux container; not yet compiled or run)
- Standalone Swift CLI to find the real HEVC encode floor on the M1 Pro and why the app sees ~7 ms vs ~1.7 ms synthetic: formats/content/resolution, back-to-back and throughput, a one-at-a-time settings sweep, desktop-like cadence x timestamp style, idle gaps (0/50/200/1000 ms), 3 sessions at once, and (`--sck`) real ScreenCaptureKit surfaces vs copies. `sh tools/vtbench/build.sh && tools/vtbench/vtbench` (~2.5 min, `--quick` ~30 s); README in the folder.

## 2026-12-11: screen off on GNOME, share.py dies with the app
- GNOME only adds the portal's virtual monitor (`Meta-N`) once its stream runs: share.py now turns screens off from the main loop, retrying every 250 ms until it is there (10 s at most), then turns off every other screen (Mutter can also switch on a closed laptop panel when the monitor set changes). Before, it refused ("no other screen would stay on") and nothing went dark on brellias-server.
- GNOME virtual monitor size: share.py asks the stream for the viewer's width/height (Mutter sizes `Meta-N` from the negotiated caps; 1280x720 otherwise; a fixed framerate in the caps fails). If negotiation fails it starts over without a size. Verified on brellias-server 2026-12-11: Meta-0 2560x1440@60, ~42 fps while the pointer moves, 1 fps idle; screens off and back on. CPU while sharing: gnome-shell ~58%, share.py ~58% (system-memory BGRx copy into VA; DMA-BUF not tried on GNOME).
- share.py sets PR_SET_PDEATHSIG, so a killed ScreenBridge no longer leaves it holding the portal session and virtual monitor.

## 2026-12-10: Start menu entry for the self-updating PC copy
- The tray adds `%APPDATA%\Microsoft\Windows\Start Menu\Programs\ScreenBridge.lnk` when it runs from `%LOCALAPPDATA%\Programs\ScreenBridge` and the entry is missing (`update::start_menu_entry`, IShellLinkW; logged in update.log). No Startup/Run entry.

## 2026-12-10: Linux machines as full clients (0.3.0-beta.3)
- Home lists the Deck and the server as clients (`config.json` `linux_client` = its id; empty = the Mac). Start sharing with one: no Mac link; the PC opens a viewer (`viewer::open_tcp`) on the first enabled display's monitor that connects to its share server (TCP 47813, `i <pc_id>`, `s w h w`, `h` every second, length-prefixed H.264 NALs), and the keyboard and mouse go to it at once (`kvm::set_client`/`go_client`, the Deck path). The switch hotkey toggles to it; Pause/Break comes back and minimizes the viewer. Start adds the machine to `kvm.json` `machines` if missing.
- Linux: `screenbridge.service` is wanted by `graphical-session.target` on the Deck and brellias-server (starts at desktop login; Deck only in Desktop Mode). auto_connect stays false. Undo: `systemctl --user remove-wants graphical-session.target screenbridge.service`.
- Linux share needs in its distrobox: python3-gobject, pipewire-gstreamer, gstreamer1-plugins-good, gstreamer1-plugins-bad-free, libva-utils and a VA driver with H.264 encode (Deck: RPM Fusion `mesa-va-drivers-freeworld`; server: RPM Fusion nonfree `intel-media-driver`). Installed by hand 2026-12-10; not yet in any setup script.
- share.py: virtual monitor first, else mirrors an existing screen (`SB_SHARE_MIRROR=1` forces mirroring); each kind keeps its own portal token. `kscreen-doctor` runs through `distrobox-host-exec` when the box lacks it.
- Home → a chosen Linux machine: "Turn off its own screen while sharing" (`config.json` `blank_screen`, ids). The viewer sends `s w h w 1`; share.py, only beside a virtual monitor, turns the machine's other screens off (KDE: kscreen-doctor; GNOME: Mutter DisplayConfig, temporary config) and lists them in `blanked.json`; share.rs runs `share.py restore` after each share and at start, so a crash or a dropped PC (3 s lease) brings them back. Untested on the machines.
- machines.json: one entry per machine. An entry not heard for 30 s while another with its name or IP was is dropped as an old id of it (`config::merge_machines`), and `linux_client`, `blank_screen` and kvm.json `machines` move to the newer id. Linux on a Steam Deck (DMI Jupiter/Galileo) announces itself as "Steam Deck". Linux makes its id from /etc/machine-id (hashed) when config.json has none: brellias-server's config.json kept no pc_id (save() never landed; cause unknown, not permissions), so it announced a new id at each start.
- share.py: the portal's host Registry is optional (xdg-desktop-portal < 1.19, Zorin 18/Ubuntu 24.04, lacks it; sharing from the server failed on it).
- Built and run on the PC from D:\sb-flow (21/21 tests). Not yet tried end to end by the owner. Screen sharing on GNOME (Zorin) unverified (share.py's resize uses kscreen-doctor, KDE only).
## 2026-12-10: Mac video sender: latency probe, pacing, inactive-display cap (0.3.0-beta.4; compiled on the Mac, not yet run)
- Written in a Linux container; compiles clean on the Mac (2026-12-10, `mac/build.sh` in a scratch clone). Not yet run: check the log first.
- Latency probe (`0x03` + PC reply `T…`, docs/PROTOCOL.md "Latency probe"): per-second `latency display N` log lines replace `timing display N`. Network/PC columns need the matching PC build.
- `Screen.swift`: chunk 1400 (was 1200); video marked DSCP AF41 + service class VI; global `Pacer` at 95% of the adapter's link speed (`net.pace`); Mac-side drops counted; displays the pointer left 3 s ago capture at 30 fps (`cap.inactive`); two refinement re-encodes after motion stops (`enc.refine`); frames macOS marks unchanged are skipped when the cursor overlay is on; VT `MaxFrameDelayCount` 0 (`enc.delay0`), `MaxKeyFrameInterval` 1e6, `MaximizePowerEfficiency` off; AVCC→Annex-B in place.
- Expected (estimates, unmeasured): fewer Mac-side drops and keyframe loops on the 100 Mbit dongle; on that link frame size sets a floor of ~8 ms per 100 KB (`rx` column), which only a gigabit adapter removes.
## 2026-12-10: bandwidth/latency benchmark + Linux stream tweaks (0.3.0-beta.4; Linux changes not yet run on the Deck)
- `tools/bench/`: reproducible clips, x265/x264 baselines, a tile-codec prototype and a latency budget; results and verdicts in `tools/bench/RESULTS.md` (x265 is a stand-in for VideoToolbox). Main findings: 3 displays x 30 Mbps saturate the 100 Mbit dongle; a large frame takes 11-18 ms on it (1-2 ms on gigabit); "5x faster" is impossible at 60 Hz; lower resolution/fps don't help desktop content.
- Linux extra monitor (`share.rs`, `share.py`): TCP_NOTSENT_LOWAT 128 KB on the video socket (a slow link now drops frames at the source instead of queueing seconds of video; checked with a loopback test), vah264enc `cpb-size` 0.5 s (was 2 s), `key-int-max` 1024 (was 240, a keyframe burst every 4 s), `target-usage=7` (fastest). Linux viewer: no setsockopt per datagram. `cargo check`/`cargo test` pass in a container; nothing run on the Deck.

## 2026-12-10: host/client flow and main window on the PC (uncommitted, on top of the Machines work)
- Nothing connects at startup: `auto_connect` is gone from `config.json` and KVM sharing is a runtime flag (`kvm.json` `enabled` is no longer read or written).
- The settings window is now the main window "ScreenBridge" (one instance; opens on a manual start and on tray double-click, not after an update restart). New **Home** tab: host = this PC; client = a discovered Mac (radio list, saved as `mac_name`); **Start/Stop sharing** posts `WM_START`/`WM_STOP` to the tray window. Start = link + all enabled displays on + KVM; Stop = all off. Linux machines are listed with their hotkey.
- The tray writes `status.json` (sharing, link and KVM text) for the window. Tray menu: Start sharing with <Mac>/Stop sharing, Open ScreenBridge…; the separate Connect and "Share keyboard & mouse" items are gone. The Mac picker moved from Displays to Home.
- Look: left sidebar (Home, Displays, Layout, Keyboard, Clipboard, Machines; sharing dot at the bottom), bigger text and spacing, rounded cards, blue accent, light/dark follows Windows. Home: status card with Start/Stop, Host card, Client cards (pick a Mac; Linux machines shown greyed with their hotkey). Save bar only on settings pages, Save enabled only with changes.
- v1 built and run on the PC from worktree D:\sb-flow (branch `flow`, not committed), owner-tested: needed a Windows Firewall allow for the new exe path to see the Mac. The visual overhaul is type-checked only.

## 2026-12-10: Machines on the PC (uncommitted, on top of `unified` 38bdc02)
- The tray app also listens for Linux "target" announcements on 47801 and keeps them by id in `machines.json` (name, IP, ports, last seen).
- `kvm.json` `machines`: the Linux machines the PC's keyboard and mouse can switch to, each with its own hotkey. Settings → Machines lists what was heard (online = heard in the last 10 s) and turns them on. An old `deck`/`deck_hotkey` is moved into `machines` on load (as "Steam Deck", by IP until heard by id).
- On connecting to a Linux machine the PC first sends `i <pc_id>` (its seat id). Builds, 20 PC tests pass; not tested against the Deck yet.

## 2026-12-10: PC receiver latency probe and stability (0.3.0-beta.4; type-checked only, not yet run)
- Probe: the viewer answers the Mac's per-frame `0x03` packet with `T<id> <cap> <enc> <rx_us> <dec_us> <pres_us>` (docs/PROTOCOL.md). Linux viewer answers too. Decoded pictures are matched to their frame by MF sample time.
- `bench.txt` now also writes `video,` rows (per display per second: counts, drops, keyframes, `K` requests, stalls, p50/p95/max of receive/decode/present/total, arrival interval, present cadence, present→screen from DXGI frame statistics, DWM composition mode).
- Changes: swapchain 3 buffers; pointer-only presents use DXGI_PRESENT_DO_NOT_WAIT (skipped and retried 1 ms later instead of blocking video); frame deadline counts from the last chunk received (big keyframes on the 100 Mbit link are no longer abandoned while still arriving); `K` not repeated while a keyframe is arriving and backs off 200/400/800 ms; decoder creation no longer trips the 80 ms stall flush.

## Git state
- Mac, branch `unified`: HEAD `ffa50c4` "Docs: record KVM toggles commits". Uncommitted: Mac → Deck (`KVM/Host.swift`, `Display/Viewer.swift`, edits in `Display/Screen.swift`, `KVM/KVM.swift`, `main.swift`, `softenc.c`, `build.sh`, `HIDHelper/main.cpp`) and these docs (2026-12-01). Awaiting owner review.
- PC (`D:\Github\screenbridge`, branch `kvm-pc`): HEAD `2cdb740` "KVM: configurable iPad jump edge, mouse profile, raw-input fix". Untracked there: `docs/trailer-script.md`, `windows/bench-run.cmd`, `bench-run.vbs`. (`bench-run.*` are needed by the `sbrun` scheduled task.)
- Committed 2026-11-26, not pushed: Mac `unified` 406b9e2, PC `kvm-pc` 3adec13 (hardening + KVM toggles / 1000 Hz).
- Nothing pushed anywhere. The two branches are unmerged.

## Works (owner-tested)
- Virtual displays (3 from the Mac: one 2560x1440 main, one 1920x1080 left, one 1920x1080 right) streamed to the PC, HEVC/H.264.
- Native KVM: PC↔Mac mouse, keyboard, media keys, clipboard (text/PNG/files), edge crossing both ways, Mac display arrangement from the PC, iPad via Universal Control.
- **PC bottom edge → iPad jump** (new, 2026-11-04): works. Pointer on the iPad feels slightly slower than via the Mac route; owner said "it's OK", cause never found.
- Mouse features in-process on the Mac: per-device speed, scroll reverse, middle-drag scroll, gestures, Dock swipes. Pointer watchdog re-enables taps.
- Move pacing (`MovePacer`) smooths incoming pointer deltas.

## Incident 2026-11-05 (fixed)
Mouse/keyboard/iPad dead, screens fine, even after reboot. Cause: old LaunchDaemon `com.matias.vhid-bridge` (root, `vhid-bridge … 47812 192.168.1.97`) started at boot and held port 47812; the new app retried silently. Fix: owner ran `sudo launchctl bootout system/com.matias.vhid-bridge; sudo launchctl disable …`. Verified: log shows `kvm: listening on 47812` + `PC connected`. **Not yet verified across a reboot.**

## 2026-11-14 changes
- Mac `KVM.swift`: stale-connection fix (per-connection thread, keepalive, send timeout), push-return needs continuous push after a 0.6 s grace, lease 3 s, `tripEndedAt` stops failed trips re-learning `kvm.ipad`, bind failures logged, pointer speed scale `kvm.gain` (UserDefaults, live, set to 1.5; default 1).
- PC `kvm.rs` (`kvm-pc`): lease 3 s, stricter `ipad_push` (slide reset, 400 ms dwell). Cause of the "drift left, then back to PC" bug was `ipad_push` firing on the bottom row.
- PC `kvm.rs`: `show_viewers()` is called on edge entry (`enter_at`) and on every `leave`, so the Mac screen viewers come up fullscreen when you cross and minimize when you return (the hotkey already did this). Owner-tested.
- PC `kvm.rs`: Raw Input (`WM_INPUT`, `raw_proc`) sends the mouse's raw counts instead of Windows-accelerated deltas (`raw: true` in `kvm.json`; `false` goes back to the old way). Mac `kvm.gain` = 1.0 felt right (owner: "perfect"). Mac also holds a `beginActivity` token (App Nap guard).
- Measured: network ~1.4 ms to PC, no packet problems. Mac under memory pressure (15 GB used, 6 GB compressed) and Content Caching on.

## 2026-11-15: latency findings
- Lag is the screen stream, not input: with the MacBook screen the KVM feels great. Wired ping 1.7 ms; Wi-Fi is much worse (Mac avg 12 ms/spikes 91; PC→Mac 51/177), so stay wired.
- 120 fps on the 2560x1440 felt same or worse; back to 60.
- Timing probe (`timing display N` log lines): capture lag ~0, Mac encode was 9.5 ms. Low-latency rate control off (pref `enc.llrc` = false, overrides the viewer's `L`) gives ~7 ms and owner says it feels better. Bitrate has no effect; H.264 is slower (8.4 ms). ~7 ms looks like the hardware floor.
- Next suspects: PC decode/present (~8 ms refresh wait at 60 Hz), `MovePacer` 6 ms.
- Gotchas: after the PC app is killed the Mac keeps a stale video session, so restart the Mac app. Never round-trip `config.json` through PowerShell JSON cmdlets (corrupts UTF-8 `mac_name`); use `[IO.File]::ReadAllText/WriteAllText` with UTF-8 no BOM.

## 2026-11-19: display identity + network picker (deployed and verified)
- PC sends `label` (EDID model name from the registry, " 2"/" 3" for identical models) and `key` (stable monitor device path) in `layout` and `add`. Mac names the display "<label> (ScreenBridge)" and uses serial = FNV-1a(key), productID 0x1000, so each physical monitor keeps its arrangement whatever slot it sits in. Old PCs (no key) keep the slot-based identity. One-time re-arrange needed after the first run. `retina.N` pref is still per slot.
- Mac menu "Network": Automatic or an active interface (`Net.swift`, pref `net.iface`). Sockets are pinned with `IP_BOUND_IF` (announce, control listener, KVM listener, video UDP). Picking one relaunches the Mac app. PC `kvm.json` host `"auto"` follows the discovered Mac IP (`kvm.rs` `resolve_host`); a fixed IP in `kvm.json` breaks when the Mac switches interface. No PC-side picker: Windows routes by destination.
- Verified 2026-11-19: three displays named "C24F390 1/LG ULTRAGEAR/C24F390 2 (ScreenBridge)" with the same hashed serials across restarts; `net.iface` en0 (Wi-Fi) and en7 (Ethernet) each bound every socket to that IP and the PC reconnected KVM at the new IP. Not checked: the menu itself, the arrangement.
- **Ghost displays:** if the built-in screen is asleep, macOS neither tears down nor creates virtual displays: the old ones linger and new ones are "refused". `caffeinate -u -t 2` wakes it and the ghosts vanish; then relaunch. Seen 2026-11-19 after leaving the Mac idle.

## 2026-11-26: iPad jump fixed + configurable (deployed on both)
- Cause of "PC→iPad stopped": Mac `kvm.ipad` had learned `left` of display 1 (between screens), so every `E` failed. Also the PC app was not running.
- Mac: `Layout.edgeUnderCursor` ignores edges with a display beyond them (`Layout.free`); `startTrip` tries the learned edge (1 s), then each free edge, main display first (0.5 s each), and learns the one Universal Control takes (`kvm: iPad learned at …`).
- PC: `kvm.json` `ipad_side` (bottom/top/left/right/off, default bottom) and `ipad_screen` (index as "PC n" in Layout, null = primary); Layout tab has "Jump to the iPad from" combos and draws the jump edge purple. Owner-tested 2026-11-26: bottom of main screen → iPad works. Other sides untested.

## 2026-11-26: KVM toggles and 1000 Hz motion (deployed and owner-tested 2026-11-26; virtual HID has no linear accel, so `kvm.gain` fallback is live)
- PC `kvm.json`: `edge_continuity` (true), `ipad_without_edge` (false), `screen_change` (true), `poll_ms` (1; 1/2/4 in Settings → Layout). `c` line has a 5th token (edge continuity); the Mac skips its return edge when it is `0`. With `screen_change` off, edge crossing/return/lease expiry leave the viewers alone; `switch()` (hotkey) always shows/minimizes them.
- PC raw path: `raw_proc` reads atomics (`RAW_MODE`, `GAIN_BITS`, `POLL_MS`) and flushes per event at 1 ms (else every `poll_ms`); flusher is a 2–4 ms tail; `mouse_proc` returns at once on remote moves in raw mode (no `GetCursorPos`/re-park).
- Mac `MovePacer`: caches `kvm.gain` (refreshed on in-app defaults changes; an external `defaults write` needs a relaunch); packets <5 ms apart are sent at once, slower ones are still spread over 2 ms ticks.
- Mac gain: the Windows speed now goes into the virtual pointer's linear `accel` (`kvm.gain` = 1) when the virtual HID has `HIDUseLinearScalingMouseAcceleration`; else old path (`accel` 1, `kvm.gain` = speed). Log: `pointer: virtual HID linear=…`.
- Caveat: the Razer mice deliver 125 Hz on the PC, so the per-event path only helps once the source is faster.

## 2026-11-26: hardening from a code review (deployed and live-checked 2026-11-26, uncommitted)
- Mac `Screen.swift`: the viewer's `L` repeat no longer rebuilds the encoder every 2 s (pref `enc.llrc` applied in `handle`, LLRC ignored for software codecs); encode-failure count reset moved onto the encoder queue.
- Mac `KVM.swift`: also accepts the PC IP the display agent approved (`Agent.activePCIP`); input right after `e` is kept; moves dropped while an iPad trip probes; `end()` stops the trip timer and resets `MovePacer`; reader-exit disconnect only for the current fd.
- Mac `Agent.swift` (`Session` write-after-close), `Clipboard.swift` (decode off main, `KVMFILES` length/count checks), `Gestures.swift` (middle-button release honoured in ignored apps).
- Helper: refuses peers that are not ScreenBridge signed by the helper's own team (`LOCAL_PEERTOKEN` + `SecCodeCheckValidity`; tested: dev-signed accepted, other identifier or ad-hoc refused); releases all keys when the driver connects; fixed uninitialised `uid` and line-size check.
- PC `kvm.rs`: socket lock no longer held during writes (2 s write timeout); 12 MB line cap; new hooks installed before old ones are removed (the 2 s rehook while remote stays, to keep ahead of Synergy); `leave()` sends `r` and resets wheel state; checked math in `dib_to_png`/`unpack_files`; header fixed. `config.rs`/`kvm.rs` defaults: `low_latency_rc` false, KVM host `"auto"` (existing config files keep their values).

## 2026-12-01: Linux (Steam Deck) and Mac-as-host (uncommitted; Deck checkout `~/Github/screenbridge`, branch `linux`, on top of `3adec13`)
- `linux/` (Rust, built in distrobox `screenbridge`, host KDE/Wayland): Mac display → Deck viewer (owner: "Looks good"), KVM receiver through `/dev/uinput` (`kvm.rs`; pointer owner-tested, typing/clicks/scroll not confirmed), extra monitor (`share.rs` + `share.py`).
- Extra monitor: Deck makes a virtual monitor through the ScreenCast portal (KDE asks once, then `share-token`), hardware H.264 to the Mac on TCP 47813. The Mac (`Display/Viewer.swift`) shows it full screen while ⌃⌥⌘K (`KVM/Host.swift`) drives the Deck. Owner confirmed it shows (2026-12-01, at 1920x1080).
- Extra monitor resolution: the Mac sends its panel size below the camera; `fit()` in `share.py` adds it as a KDE custom mode (the portal hard-codes 1920x1080, and KWin 6.6.4 never saves custom modes, so every session adds it again), sets the scale once and moves neighbours it would reach. Verified with the test viewer (3024x1900, layout unchanged over two sessions); the Mac build that sends it is installed (2026-12-01), not yet confirmed by the owner. `pipewiresrc` 1.4 can't change resolution mid-stream, so `share.py` reopens the stream ("unhandled format", at most 20 times).
- Extra monitor speed: encoder ceiling ~31 fps at 3024x1900, ~73 fps at 1920x1080 (2026-12-01, noise picture, Deck busy with a flatpak update); 16-31 fps seen with glxgears partly on it.
- Bugs found: the portal closes the session when the D-Bus connection that opened it goes away (`portal.bus` keeps it); DMA-BUF negotiation between KWin 6.6.4 and PipeWire 1.4.10 fails most of the time, so `share.py` asks for plain memory (BGRx).
- Crash 16:20 (SIGFPE): Bazzite's SDL 3.4.0 divides by `(int)scale` when a 0.75-scale monitor goes to 1 (`handle_wl_output_done`; the dump had 0.75). Fixed upstream; `build.rs` now ships the container's SDL 3.4.20 next to the app (rpath `$ORIGIN`). 3.4.20 survived 1→0.75→1 twice in a nested KWin; the old crash could not be replayed there (no pointer device), and the running app has not been through a live scale change.
- KDE remembered the virtual monitor as a mirror; its saved setup was edited to "extend" (2026-12-01, owner OK). Backups: `~/.config/ScreenBridge/kwinoutputconfig.{before,prefix,premode}.json` on the Deck.
- PC → Deck (NOT owner-tested; owner 2026-12-08: only Mac → Deck was tested): `deck` in the PC's `kvm.json` (the Deck's IP) and Ctrl+Shift+Alt+End (`deck_hotkey`) move the PC's keyboard and mouse to the Deck and back. The PC drops its Mac link while on the Deck and reconnects afterwards; nothing meant for the Mac (clipboard, mouse profile, layout) goes to the Deck. No edges, picture or settings fields. Code in the PC checkout (`windows/src/kvm/{mod,hooks,net}.rs`, uncommitted, on top of the uncommitted 2026-11-27 split of `kvm.rs`); tested from a scratch build (`D:\sb-deck-scratch`, `--kvm`, no tray icon, still running), normal PC build not rebuilt. 19 PC tests pass. An older PC build that saves its settings drops `deck`.
- 2026-12-08 (evening): the restart loop was the Deck viewer (auto_connect) and the PC viewer stealing the Mac's single session from each other ("Another PC connected"). Deck config.json now has auto_connect false (backup config.json.bak-20261208). Mac fixes, uncommitted: AV1 teardown flushes with EOS before deinit (softenc.c); session end reasons are logged (Agent.swift).
- 2026-12-08: the PC had been running a build from 2026-10-22; owner rebuilt `target\release` from the current checkout (15:37 local). Building over ssh fails (`cargo.exe`: "punto de montaje no confiable"); build from a PC terminal. IPs now: Mac .96, PC .97, Deck .110 (ssh alias `steamdeck` still says .69). PC `kvm.json` got `"deck": "192.168.1.110"`, Deck `kvm.json` hosts .96/.97 (backups `*.bak-20261208`). Deck app started with `systemd-run --user --unit=screenbridge` so it outlives ssh.
- Unexplained: the Mac log shows `e 0.5` then `l` at 22:18:41 and 22:18:52 around that test; probably the Mac hotkey (Home), not confirmed.
- Deck `KillUserProcesses=true`: over ssh the app lives only as long as the ssh session. No autostart yet. Mac→Deck video frame loss: postponed (Wi-Fi).

## 2026-12-10: self-update from GitHub releases (uncommitted, branch `updates`; see AGENTS.md "Releases and self-update")
- PC + Linux updater type-checked (PC for x86_64-pc-windows-msvc) and its version rules unit-tested; release lookup checked live against GitHub (finds v0.2.0). Mac `Updater.swift` not compiled yet. Nothing run on a real machine; no release made.
- The only stable release on GitHub is the old v0.2.0, so the first release must be ≥ 0.3.0.

## Known weak spots (start the bug hunt here)
0. Mac wired adapter `en11` is a USB 10/100 LAN dongle (100 Mbit max, not a cable fault). A gigabit adapter would help video and jitter.
1. ~~`KVM.serve()` logs nothing on bind failure~~ Bind failures are logged since 2026-11-14.
2. **Stuttering** the owner perceives on the PC viewer is unresolved. Measured: Google Drive paused cut lost packets 66→13 and max encode 94→69 ms, but owner says it feels the same. Mac load ~9 on 8 cores (WindowServer, Chrome, Claude app, a computer-use service). Frame-arrival jitter and presentation cadence were never measured. Real VRR was shelved; idle-display fps cap was dropped (capture already sends ~1 fps when idle).
3. Saved iPad position (`kvm.ipad` in UserDefaults: display id, edge, fraction) goes stale because display ids change on restart. `startTrip` falls back to the main display and re-saves; check other readers of that key. **Seen 2026-11-05:** the saved edge was `right` (wrong) so PC→iPad trips failed ("Universal Control didn't take over"); using Mac→iPad once re-learned `bottom` and the PC jump worked. `ucChanged` learns the edge from wherever the cursor is when Universal Control engages, so one odd crossing can poison it. **Mitigated 2026-11-26** (free edges only, trip fallback).
4. `ipad_push` (PC `kvm.rs`): fires after ≥8 mouse events over ≥400 ms with gaps ≤250 ms on the bottom row. Heuristic; could misfire on taskbar interaction or miss on a high-DPI/clamped hook.
5. `startTrip` timer (10 ms ticks, up to 1.5 s) stops on the next tick after Universal Control takes over; may send a few extra `m 0 6`. Races between `ucChanged`, `end()` and the timer are plausible.
6. Protocol is plain TCP, restricted only by source IP (`kvm.pcAddress`, default `192.168.1.97`, or the PC the display agent approved). No auth/encryption. The helper socket checks the peer's code signature (2026-11-26).
7. Log noise: `announce failed: Network is unreachable / Can't assign requested address` (every minute during network loss); `PrioritizeEncodingSpeedOverQuality rejected (-12900)` on every start.
8. ~~Docs pre-date the KVM~~ Fixed 2026-11-26, including the PC `kvm.rs` header.
9. Two `Karabiner-Core-Service` processes were seen (pids from boot and from the user session) while Karabiner-Elements is still installed; not investigated.
10. Lock/sleep/wake paths untested (owner won't test them). Lease/heartbeat (1 s) is the only protection.

## Still installed / running (retire only with owner's OK)
Synergy (service + tray + a client connected to the PC), Hammerspoon, LinearMouse, Mac Mouse Fix, SteerMouse, KvmBridge.exe on the PC, Karabiner-Elements app (the DriverKit driver itself must stay). Old daemon plist `/Library/LaunchDaemons/com.matias.vhid-bridge.plist` is disabled, not removed.

## Environment snapshot
macOS 27.3 (Darwin 27.3.0), Apple Silicon. Karabiner DriverKit VirtualHIDDevice 1.8.0 `[activated enabled]`. Helper `screenbridge-hid` running as root (label `com.matiasvivancob.screenbridge.hid`). Signed with an Apple Development identity, so TCC permissions stick.
PC was unreachable over ssh (no route to host) when this file was written; PC-side facts come from the last successful check.

## 2026-11-19: mouse tooling (deployed on both machines)
- PC: raw input only feeds `ACC` when `cfg.raw` (before, non-raw mode summed raw counts + accelerated deltas); `--mouse-profile` capture (task `sbprofile`); cached `P <json>` after `e`; `mouse,…` rows in `bench.csv` while `bench.txt` exists (off since 2026-11-26).
- Mac: `MouseBench` (pref `kvm.bench`) logs per-second `mouse bench:` lines + `~/Library/Logs/ScreenBridge-mouse.csv` (off since 2026-11-26); `P` → `kvm.pcMouse`, `kvm.gain`, virtual-pointer profile via `pointerProfile(fromWindows:)`. See docs/MOUSE.md.
- Profiles captured (Naga Trinity and Naga Pro, different USB hubs/root hubs, Synapse at 500 and 1000 Hz, with and without 1 ms timers): **always 125 events/s, gap median 8.1 ms**. Mac bench p50 8.3 ms matches. The skipping is the PC delivering 125 Hz (Synapse 4 / Razer driver / USB path), not the app or the network. Open: why; see TODO.
- PC profile stats now include `gap_p10_ms` and `devices` (raw-input device path + count); capture and remote flush loop opt out of Win11 timer coalescing (`precise_timers()`; no effect on the cadence).
- Mac `MovePacer` spreads each delta over the measured arrival gap (1–4 × 2 ms) instead of fixed 3 ticks (installed; owner: "feels better"). `P` applied on crossing: `kvm: PC mouse … speed 10, precision`, `kvm.gain` = 2.03.
- 17:56 crossing: Mac bench showed ~236 events/s, gap p50 4.1 ms, 0 skips (250 Hz, up from 125). Unknown which mouse/setting caused the change; recapture on the PC to tie it to a device.
