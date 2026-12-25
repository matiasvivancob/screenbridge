# IMPORTANTFILES.md

Paths relative to the repo root (`~/Github/screenbridge` on the Mac, `D:\Github\screenbridge` on the PC) unless absolute.

## Mac app (`mac/`, Swift, ~2.7k lines total)
| File | What it is |
|---|---|
| `Sources/main.swift` | App delegate, menu bar, starts Agent/KVM/Pointer/Gestures |
| `Sources/KVM/KVM.swift` | **Core.** TCP 47812 server, protocol (spec in header comment), sessions, lease/heartbeat, edge push return, iPad learning and trips, `MovePacer` |
| `Sources/KVM/HID.swift` | Client of the root helper's unix socket; `SMAppService.daemon` registration of the helper |
| `Sources/KVM/Layout.swift` | Display geometry, edge detection, arranging displays |
| `Sources/KVM/Clipboard.swift` | Clipboard text/PNG/`KVMFILES` sync |
| `Sources/Display/Agent.swift` | Link to the PC viewer, session, per-display settings, approvals |
| `Sources/Display/Screen.swift` | One virtual display: create, capture (ScreenCaptureKit), encode (VideoToolbox/soft), send, stats |
| `Sources/Display/Experimental.swift` | `Exp`: experimental values from the PC (`E<key>=<value>`), read before the Mac prefs |
| `Sources/Display/Cursor.swift` | Cursor overlay messages |
| `Sources/Mouse/Pointer.swift` | Per-device speed/accel, scroll direction, watchdog |
| `Sources/Mouse/Gestures.swift` | Middle-drag scroll, button gestures, Blender remap |
| `Sources/Mouse/Dock.swift` | Dock swipe gestures (port of `dockswipe.c`) |
| `Sources/softenc.c/.h`, `Bridge.h`, `CGVirtualDisplay.h` | Software AV1/VP9 encoder glue, ObjC bridge, private virtual-display API |
| `HIDHelper/main.cpp` | Root helper `screenbridge-hid`: unix socket `/var/run/screenbridge-hid.sock` → Karabiner virtual HID reports |
| `HIDHelper/com.matiasvivancob.screenbridge.hid.plist` | LaunchDaemon plist embedded in the app bundle |
| `build.sh`, `Info.plist` | Build/sign/package. Pulls Karabiner client headers (pinned rev `ac836ed`) into `.deps/kdk` |

## PC app (`windows/`, Rust; branch `kvm-pc`)
| File | What it is |
|---|---|
| `src/kvm.rs` | **Core.** Low-level mouse/keyboard hooks, park/delta, edge entry/return, `ipad_push` trip, media keys, clipboard, reconnect |
| `src/viewer.rs` | Video window per Mac display, frame stats (writes `bench.csv` when `bench.txt` exists) |
| `src/probe.rs` | Latency probe (`T` replies to the Mac's `0x03`) and the `video,` rows of `bench.csv`; shared with Linux |
| `src/pointer.rs` | Local predicted pointer: cursor state v2 (kind `0x05`) parsing, move log, prediction/reconciliation, clamping, gain learning (std only; tests: `rustc --edition 2024 --test windows/src/pointer.rs`) |
| `src/loss.rs` | Loss recovery: FEC parity (kind `0x04`) and LTR acks/refresh policy (`A`, `R`, `X`); shared with Linux; tests: `rustc --edition 2024 --test windows/src/loss.rs` |
| `src/session.rs`, `src/video.rs` | Link/session handling and decode |
| `src/config.rs`, `src/settings.rs`, `src/tray.rs` | Config dir, egui settings (Experimental page: `config::EXPERIMENTS`), tray |
| `bench-run.cmd` / `bench-run.vbs` | Launched by scheduled task `sbrun`; keep |

## Linux app (`linux/`, Rust; Deck checkout, branch `linux`, uncommitted)
| File | What it is |
|---|---|
| `src/viewer.rs`, `src/video.rs`, `src/decode.c` | Viewer for the Mac's displays |
| `build.rs` | Builds `decode.c`, copies the container's SDL next to the app |
| `src/kvm.rs` | KVM receiver (`/dev/uinput`) |
| `service.sh`, `test-service.sh` | Service starter that restarts a hung start (`install` once per machine), and its test |
| `src/share.rs`, `src/share.py` | Extra monitor for the Mac (portal + GStreamer, TCP 47813) |
| Mac: `mac/Sources/KVM/Host.swift`, `mac/Sources/Display/Viewer.swift` | Mac drives the Deck, shows its extra monitor |
| PC: `windows/src/kvm/{mod,hooks,net}.rs`, `session.rs` (`discover`), `settings.rs` (Machines tab) | PC drives Linux machines: `machines` in the PC's `kvm.json`, announced ones in `machines.json` |
| `~/.config/ScreenBridge/{config.json,kvm.json,share-token}` | Deck settings, allowed hosts, remembered portal answer |

## Automation
`.github/workflows/ci.yml`: compiles and tests the three apps; publishes testing releases from `unified`.

## Docs
`README.md`, `CHANGELOG.md`, `VERSION` (0.2.0), `docs/{ARCHITECTURE,CODECS,INSTALL,PROTOCOL,TROUBLESHOOTING,USAGE}.md` (KVM covered in USAGE, ARCHITECTURE, PROTOCOL, TROUBLESHOOTING; `MOUSE.md` for mouse diagnostics), plus `AGENTS.md`, `CLAUDE.md`, `STATUS.md`, `TODO.md`, this file.

## Runtime files (outside the repo)
| Path | Purpose |
|---|---|
| `~/Library/Logs/ScreenBridge.log` | Mac log (KVM, displays, encoder) |
| `/Applications/ScreenBridge.app` | Installed Mac app |
| `/var/run/screenbridge-hid.sock` | Helper socket |
| `/Library/LaunchDaemons/com.matias.vhid-bridge.plist` | OLD daemon, **disabled**; holds port 47812 if re-enabled |
| `/usr/local/libexec/vhid-bridge` | OLD daemon binary |
| UserDefaults `kvm.ipad` | Saved iPad position (domain: the app's bundle id); `kvm.pcAddress` is no longer read |
| `%APPDATA%\screenbridge\kvm.json` | PC KVM config (side `right`, offset, clip, hotkey `Ctrl+Shift+Alt+Home`, `ipad_side`, `ipad_screen`) |
| `%APPDATA%\screenbridge\kvm-state.json` | PC cache of `mac_geo` and `ipad` |
| `%APPDATA%\screenbridge\config.json`, `discovered.json` | PC settings and discovered Macs |
| `%APPDATA%\screenbridge\bench.txt` / `bench.csv` | Switch / output of the stats log |
| `~/.claude/plans/golden-leaping-wave.md` | Original migration plan (Mac-local) |
| `~/.claude/projects/-Users-matiasvivancob/memory/` | Claude memory (`screenbridge_app.md`, `ipad_vhid_bridge.md`) |
| `~/.hammerspoon/init.lua`, `vhid-bridge/tray/KvmBridge.cs` | Old implementations; behaviour reference only |

## Protocol quick reference (full spec: header of `mac/Sources/KVM/KVM.swift`)
PC→Mac `m b w k C r e l h c t La E` · Mac→PC `x l h g t Li X`. Port 47812, one `\n`-terminated line per message, fractions are of the bounding box of all Mac displays.

Mouse diagnostics: `mac/Sources/KVM/MouseBench.swift` (receive/pacer probe, pref `kvm.bench`),
`docs/MOUSE.md` (usage). PC side lives in `windows/src/kvm.rs` on branch `kvm-pc` (PC checkout `D:\Github\screenbridge`).
`tools/tests/mouse-bench.sh` checks the percentile maths without launching the app.
`tools/fec/vector.py` prints the FEC test vector that `windows/src/loss.rs` and the Mac's `FECEncoder.selfTestPassed` check.
