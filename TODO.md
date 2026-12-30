# TODO.md

Ordered roughly by value. Tick or delete items as they finish and mirror the result in `STATUS.md`.

## Predicted pointer (2026-12-30)
- [ ] On a Mac, compare first strokes, fast turns, drags and edges against beta.10 with `bench.txt`. Check `cursor,` jumps and `HIDMouseAcceleration` during control with LinearMouse running. Check both mixed-version pairings and iPad return. See [MOUSE.md](docs/MOUSE.md).

## Native displays while sharing (2026-12-30)
- [ ] On a test Mac, set `defaults write com.matiasvivancob.screenbridge display.native_off.test -int 15` before enabling the PC switch. Verify only ScreenBridge displays remain, the PC still shows a working desktop, and all Mac displays return at 15 s and stay on for that run. The limit starts at the first attempt and defaults to 0 (none).
- [ ] Check a second monitor, last viewer minimized/removed, switch off, Stop, lost link, quit, restart, update and forced exit. Confirm recovery without relaunch. Remove the test pref afterwards with `defaults delete com.matiasvivancob.screenbridge display.native_off.test`.
- [ ] Linux hardware check — GNOME laptop panel returns after the virtual screen disappears. KDE keeps the panel on if the virtual monitor fails to start.

## Reliability (2026-12-25, STATUS.md)
- [ ] After every machine runs beta.10: `sh linux/service.sh install` on the Deck and the server (from the release source), then log out and in once.
- [ ] See an update wait for a session to end, on the PC and the Mac.
- [ ] Mac asleep: turn a display on from the PC and check it appears (log: `trying again`).

## Self-update (2026-12-10)
- [ ] Build the Mac app once with `Updater.swift` and try Check for Updates against a test pre-release on the testing channel.
- [ ] First release v0.3.0 from `unified`; watch each machine's update log.
- [ ] Linux: confirm the user service survives the in-place restart (exec keeps the pid) and that cargo is found inside the distrobox.
- [ ] PC: watch for a Defender detection on the self-replace; if it comes, add a folder exclusion for the exe's folder.

## Stabilise (the current goal: exhaustive bug hunt, e.g. by GPT)
- [ ] Review `mac/Sources/KVM/KVM.swift` (431 lines): thread safety between the socket thread, main queue and timers; session/lease/heartbeat teardown; `startTrip`/`ucChanged`/`end` races; fd lifetime (`wq`, `fd`); partial-line handling in `read`.
- [ ] Review PC `windows/src/kvm.rs` (branch `kvm-pc`): hook thread state (`HOOKS`, `REMOTE`, `CONNECTED`), park/delta logic, stuck keys/buttons on disconnect, `ipad_push`, reconnect.
- [ ] Review `mac/HIDHelper/main.cpp`: who may connect to the socket (header says only the console user; verify how it is enforced), report splitting above 127, release-all on disconnect, behaviour when the Karabiner driver restarts.
- [ ] Review `mac/Sources/Display/Screen.swift` + `Agent.swift`: virtual display create/destroy, encoder restarts, backpressure, `last` buffer and keyframe requests, hidden-screen handling.
- [ ] Review `mac/Sources/Mouse/*` event taps: watchdog, re-enable, leaks, conflicts with Synergy/Hammerspoon if still running.
- [ ] Clipboard (`KVM/Clipboard.swift`): size limits (8 MB), `KVMFILES` container parsing (malformed input), loops between machines, never log payloads.
- [ ] Security pass: KVM TCP port accepts any connection from one IP; helper socket; anything that parses untrusted input.
- First review pass done 2026-11-26 (STATUS.md "hardening"): deployed and live-checked (helper signature, crossings); tick items as they are reviewed.

## KVM toggles / 1000 Hz (STATUS.md, 2026-11-26)
- [x] Deployed both (2026-11-26). Virtual HID reports `linear=false`, so the `kvm.gain` fallback is used; speed unchanged.
- [x] Owner-tested OK (2026-11-26): edge continuity off (hotkey only), Keep iPad edge jump, screen change off, 500/250 Hz.
- [x] Committed: Mac `406b9e2` (unified), PC `3adec13` (kvm-pc). Not pushed.

## Linux / Mac as host (STATUS.md, 2026-12-01)
- [ ] Owner test on the Deck: extra monitor with ⌃⌥⌘K (picture, pointer), typing, clicks, scroll, speed.
- [ ] Choose which computer is the host (Mac, PC or Deck). Mac → Deck works by hotkey; PC → Deck is coded but untested.
- [ ] Owner test: extra monitor at the MacBook's resolution; sharp (3024x1900, ~30 fps) or smooth (1936x1216, ~60 fps expected)? Re-measure with the Deck idle.
- [x] Rebuild the PC app (2026-12-08).
- [ ] Owner test PC → Deck (Ctrl+Shift+Alt+End).
- [x] PC → Deck in the normal PC build; Machines tab in settings (2026-12-10, uncommitted).
- [ ] The Deck's extra monitor on a PC screen (Machines tab: which monitor shows it).
- [ ] Owner test: the Deck shows up in the PC's Machines tab and the PC becomes its seat (`i <id>`); then the Mac's `hosts` entry is the only IP left to edit on network changes.
- [ ] Deck: change the extra monitor's scale while the app runs (crash fix check). Drop the bundled SDL in `build.rs` once Bazzite has 3.4.20.
- [ ] Deck: edges, clipboard, tray, autostart, settings.
- [ ] Retry DMA-BUF in `share.py` after a KWin/PipeWire update; Mac → Deck frame loss over Wi-Fi.

## Experimental page (STATUS.md 2026-12-11, worktree `wt-exp`)
- [ ] Build the Mac app (Swift not compiled: `Experimental.swift`, `Screen.swift` `applyExperimental`). Flip one switch on the PC, Save, and check the Mac log for `experimental: key=value (from PC)` and, for send queue/colour, an encoder restart line.
- [ ] Check that turning Matched colour tags off live (SCStream `updateConfiguration` with the default colour space) works, or make it "applies at next share".
- [ ] From now on: each new idea or test gets a key in `config::EXPERIMENTS` (+ `Exp.ranges` for Mac keys), off by default. Move the A/B items below to this page instead of `defaults write`.

## Mac encode latency (STATUS.md 2026-12-11, worktree `wt-encode`)
- [ ] Build the Mac app (Swift not compiled). Check the log for `capture 420v …, IOSurface yes, colour …` per display, any `rejected`/`refused a colour tag`, and `mode … at 120 Hz` on a 120 fps display.
- [ ] A/B one pref at a time, ~2 min of the same use each, compare `enc` and `send` p50/p95 in `latency display N`: `defaults write com.matiasvivancob.screenbridge enc.sendq -bool false`; `enc.color -bool false`; `enc.refine -int 2` / `0`; `enc.refine.yield -bool false`; `cap.away -int 3000`. Relaunch after each.
- [ ] If `enc.color` changes picture colours on the PC (should look the same or more correct), report it.
- [ ] 120 fps on the 1440p display: Settings → per display "120 fps" or "auto"; check the Mac log mode line and the viewer title fps. Watch the other displays' `enc` p95 (more engine load).
- [ ] If contention still dominates p95: try `cap.inactive -int 20`, or staggering (vtbench F `3-staggered`).

## Local predicted pointer (STATUS.md 2026-12-11, worktree `wt-local-cursor`)
- [ ] Build the Mac app (Swift not compiled yet); check the log for `cursor state v2` per display.
- [ ] With `bench.txt`: `cursor,` rows: `lag_*` (what prediction hides) and `jump_*` (should stay a few points; large p95 = rubber-banding). Watch `corr*` settle near 1; far from 1 means the Mac's gain estimate (`PointerAck` scale) is wrong.
- [ ] Owner test: fast flicks, slow drags, crossing between the three Mac displays, pushing into edges and corners, the PC→Mac and Mac→PC edges, the iPad jump and Universal Control (pointer must vanish from the PC monitors), typing (pointer stays visible), `local_cursor: false` in kvm.json gives the old behaviour.
- [x] Settings window toggle for `local_cursor`: Experimental page (2026-12-11, `wt-exp`).

## Known issues to fix
- Display identity + network picker are deployed (STATUS.md). Left: owner arranges the displays once, checks the Network menu, then commit. PC `kvm.json` host must stay `"auto"`.
- [x] Log a clear error when port 47812 can't be bound (names the owner if possible) instead of retrying silently. (`KVM.serve`)
- [ ] Confirm the old daemon stays off after a reboot.
- [ ] Perceived stutter: add PC-side measurement of frame inter-arrival and present-time jitter per display, then decide (pacing fix vs Mac CPU load vs VRR). Ask the owner whether pointer or content stutters, during drag/scroll or steady motion, which display.
- [ ] iPad pointer feels slower after the PC-bottom-edge jump (owner accepts it; low priority). Idea: compare HID report rates between the two routes.
- [x] Stale/poisoned `kvm.ipad`: trips now fall back to every free edge and re-learn (2026-11-26). PC→iPad owner-tested; non-bottom `ipad_side` untested.
- [ ] Reduce/dedupe log noise (announce failures, `-12900`).

- [ ] Low-latency RC: PC default is now `false` (2026-11-26, new configs only) and Mac pref `enc.llrc` overrides. Left: set the existing PC `config.json` to false or drop the option.
- [ ] Measure PC decode/present latency per display; consider removing the 6 ms `MovePacer`.
- [ ] Build and run the Mac sender changes of 2026-12-10 (probe, pacing, `cap.inactive`, `enc.refine`, `enc.delay0`); A/B each pref with the `latency display N` lines.
- [ ] Loss recovery (STATUS.md 2026-12-10, worktree `wt-loss-recovery`): build the Mac app, check the log for `video: FEC self-test passed` and `FEC 1 parity per 20 chunks` per display; with `bench.txt`, compare `fec_recovered`/`key_requests` in `bench.csv` and `key`/`req K` in `latency display N` against the current build.
- [ ] LTR A/B: `defaults write com.matiasvivancob.screenbridge enc.ltr -bool true`, relaunch; expect `long-term references on`, then `ltr N` > 0 and `req R` instead of `K`. Watch for smeared/corrupt pictures after a loss (MF HEVC decoder with an LTR refresh after a gap is untested); if seen, `enc.ltr` false. Also try H.264 (LTR was introduced for H.264 low-latency; HEVC low-latency LTR is reported to work on recent macOS).
- [ ] Tune `net.fec` (10 = more parity, survives longer bursts) from `fec_recovered` vs remaining `K` requests.
- [ ] If losses are bursts longer than the group count (PC socket overflow), FEC can't fix them: watch `stalls` and consider a larger SO_RCVBUF or Reed-Solomon.
- [ ] Gigabit USB-C Ethernet adapter on the Mac: on 100 Mbit/s every 100 KB frame takes ~8 ms on the wire.

## Cleanup and docs
- [x] Update docs for the unified KVM, the helper, the iPad trip (`E`/`X`) and the port clash (2026-11-26), and the PC `kvm.rs` header.
- [x] Commit the five agent docs (af1ee3f).
- [ ] Merge or reconcile `kvm-pc` and `unified`; decide what goes to `main`. Don't push without asking.
- [x] Update memory `screenbridge_app.md` (2026-11-26).
- [x] Remove untracked helper files on the PC (done 2026-11-26; `bench-run.*` kept for `sbrun`, `docs/trailer-script.md` left alone).

## Plan phases still open
- [ ] Phase 4: SwiftUI settings window (Displays, KVM, Mouse per device, Gestures, Clipboard) and merged menu bar.
- [ ] Phase 6: retire Synergy, Hammerspoon, LinearMouse, Mac Mouse Fix, SteerMouse, KvmBridge.exe, Karabiner-Elements app (driver stays). **Ask before each uninstall.**

## Ideas, not approved
- Adaptive refresh / VRR for the viewer (shelved until jitter is measured).
- Authentication/encryption for the KVM link.

## Mouse equivalence tooling
- [x] Capture profiles: both Razer mice report 125 Hz on the PC (see `docs/MOUSE.md`). Skipping originates there.
- [ ] Find why Windows delivers 125 Hz: in Synapse read each mouse's polling rate and toggle 500→1000; try a non-Razer mouse or a direct motherboard port; stop Razer services for a test capture (needs owner OK); browser mouse-rate checker as an independent measurement.
- [x] Cross once so `P` applies; `kvm: PC mouse` seen, `kvm.gain` = 2.03.
- [ ] Check whether travel matches Windows; compare `mouse bench:` skips before/after the adaptive pacer.
- [x] Turn both benches off afterwards (`defaults write com.matiasvivancob.screenbridge kvm.bench -bool false`, delete PC `bench.txt`).
- [ ] Exact per-event timing attribution remains distinct from next-motion-write/next-pacer-submission probes.
