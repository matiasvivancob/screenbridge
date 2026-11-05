# STATUS.md

Last updated: 2026-11-05. Update this whenever state changes.

## Git state
- Mac, branch `unified`: HEAD `4d27585` "KVM: jump from PC bottom edge straight to the iPad". Clean except the five new doc files until committed.
- PC (`D:\Github\screenbridge`, branch `kvm-pc`): HEAD `e31632e` "KVM: push the PC main screen's bottom edge to jump to the iPad". Untracked helper files there: `docs/trailer-script.md`, `windows/bench-run.cmd`, `bench-run.vbs`, `mons.ps1`, `mons.txt`, `shot.png`, `shot.ps1`. (`bench-run.*` are needed by the `sbrun` scheduled task.)
- Nothing pushed anywhere. The two branches are unmerged.

## Works (owner-tested)
- Virtual displays (3 from the Mac: one 2560x1440 main, one 1920x1080 left, one 1920x1080 right) streamed to the PC, HEVC/H.264.
- Native KVM: PC↔Mac mouse, keyboard, media keys, clipboard (text/PNG/files), edge crossing both ways, Mac display arrangement from the PC, iPad via Universal Control.
- **PC bottom edge → iPad jump** (new, 2026-11-04): works. Pointer on the iPad feels slightly slower than via the Mac route; owner said "it's OK", cause never found.
- Mouse features in-process on the Mac: per-device speed, scroll reverse, middle-drag scroll, gestures, Dock swipes. Pointer watchdog re-enables taps.
- Move pacing (`MovePacer`) smooths incoming pointer deltas.

## Incident 2026-11-05 (fixed)
Mouse/keyboard/iPad dead, screens fine, even after reboot. Cause: old LaunchDaemon `com.matias.vhid-bridge` (root, `vhid-bridge … 47812 192.168.1.97`) started at boot and held port 47812; the new app retried silently. Fix: owner ran `sudo launchctl bootout system/com.matias.vhid-bridge; sudo launchctl disable …`. Verified: log shows `kvm: listening on 47812` + `PC connected`. **Not yet verified across a reboot.**

## Known weak spots (start the bug hunt here)
1. `KVM.serve()` loops on `listenSocket()` failure with `sleep(5)` and logs nothing. Hard to diagnose (see incident).
2. **Stuttering** the owner perceives on the PC viewer is unresolved. Measured: Google Drive paused cut lost packets 66→13 and max encode 94→69 ms, but owner says it feels the same. Mac load ~9 on 8 cores (WindowServer, Chrome, Claude app, a computer-use service). Frame-arrival jitter and presentation cadence were never measured. Real VRR was shelved; idle-display fps cap was dropped (capture already sends ~1 fps when idle).
3. Saved iPad position (`kvm.ipad` in UserDefaults: display id, edge, fraction) goes stale because display ids change on restart. `startTrip` falls back to the main display and re-saves; check other readers of that key.
4. `ipad_push` (PC `kvm.rs`): fires after ≥8 mouse events over ≥150 ms with gaps ≤250 ms on the bottom row. Heuristic; could misfire on taskbar interaction or miss on a high-DPI/clamped hook.
5. `startTrip` timer (10 ms ticks, up to 1.5 s) stops on the next tick after Universal Control takes over; may send a few extra `m 0 6`. Races between `ucChanged`, `end()` and the timer are plausible.
6. Protocol is plain TCP, restricted only by source IP (`kvm.pcAddress`, default `192.168.1.97`). No auth/encryption.
7. Log noise: `announce failed: Network is unreachable / Can't assign requested address` (every minute during network loss); `PrioritizeEncodingSpeedOverQuality rejected (-12900)` on every start.
8. `docs/PROTOCOL.md`, `ARCHITECTURE.md`, `USAGE.md` pre-date the unified KVM and don't describe it (the KVM.swift header does).
9. Two `Karabiner-Core-Service` processes were seen (pids from boot and from the user session) while Karabiner-Elements is still installed; not investigated.
10. Lock/sleep/wake paths untested (owner won't test them). Lease/heartbeat (1 s) is the only protection.

## Still installed / running (retire only with owner's OK)
Synergy (service + tray + a client connected to the PC), Hammerspoon, LinearMouse, Mac Mouse Fix, SteerMouse, KvmBridge.exe on the PC, Karabiner-Elements app (the DriverKit driver itself must stay). Old daemon plist `/Library/LaunchDaemons/com.matias.vhid-bridge.plist` is disabled, not removed.

## Environment snapshot
macOS 27.3 (Darwin 27.3.0), Apple Silicon. Karabiner DriverKit VirtualHIDDevice 1.8.0 `[activated enabled]`. Helper `screenbridge-hid` running as root (label `com.matiasvivancob.screenbridge.hid`). Signed with an Apple Development identity, so TCC permissions stick.
PC was unreachable over ssh (no route to host) when this file was written; PC-side facts come from the last successful check.
