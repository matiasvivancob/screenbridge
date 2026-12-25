# AGENTS.md — ScreenBridge

Read this first, then `STATUS.md`, `TODO.md`, `IMPORTANTFILES.md`. Keep all five current: when you change behaviour, update the matching file in the same change.

## What it is
One native app per machine that extends the Mac's screens onto a Windows PC and shares one mouse/keyboard/clipboard between them, including onto an iPad via Universal Control.

- **Mac:** Swift menu-bar app `ScreenBridge.app` (`mac/`), plus a root helper `screenbridge-hid` (C++, `mac/HIDHelper/`).
- **Linux (Steam Deck, in progress):** Rust app in `linux/`, see `STATUS.md`.
- **PC:** Rust app `screenbridge.exe` (`windows/`): tray, settings, viewer, KVM hooks.
- It replaces Synergy, Hammerspoon, LinearMouse, Mac Mouse Fix and KvmBridge.exe. Some are still installed (see `STATUS.md`).
- Plan: `~/.claude/plans/golden-leaping-wave.md` (Mac-local, not in the repo). Phases 0-3 and most of 5 are done; 4 and 6 are open.

## Branches (important)
- `unified` holds Mac, PC and Linux (PC branch `kvm-pc` merged 2026-12-08) and is pushed; releases are tagged from it. `main` is the old 0.2.0 release.
- PC checkout: `D:\Github\screenbridge`. **Do not push** unless the owner asks.

## Owner rules (non-negotiable)
- Plain, jargon-free explanations. Terse. Minimum code that needs to exist.
- **Commit only when the owner agrees.** Commit messages end with `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>` (use the attribution of whichever agent you are).
- **Ask before any uninstall** (Synergy, Hammerspoon, LinearMouse, Mac Mouse Fix, Karabiner). Quitting an app is not uninstalling; still ask for Synergy.
- Never log clipboard contents.
- The owner will not test lock/sleep, so don't plan verification that needs it.
- Don't touch system services (`launchctl`, `sudo`) without asking. The owner runs those.

## Architecture in 10 lines
- Video: Mac creates virtual displays (private `CGVirtualDisplay`), captures with ScreenCaptureKit, encodes (VideoToolbox H.264/HEVC; software AV1/VP9), sends to the PC viewer. Capture only delivers frames when the screen changes.
- Control: TCP **47812**, line protocol, PC connects to the Mac. Spec in the header of `mac/Sources/KVM/KVM.swift` (the source of truth; `docs/PROTOCOL.md` covers the video link and is older).
- The PC decides when to cross: it hooks mouse/keyboard (low-level hooks), sends `e <f>` at the edge, parks its own cursor and streams deltas. The Mac replays them through the root helper so macOS (and Universal Control) sees real HID.
- Helper: unix socket `/var/run/screenbridge-hid.sock` (accepts only the console user's process signed as `com.matiasvivancob.screenbridge` by the helper's own team; identifier only if the helper is ad-hoc), registered via `SMAppService.daemon` (label `com.matiasvivancob.screenbridge.hid`). Uses the Karabiner DriverKit VirtualHIDDevice driver (1.8.0), which must stay installed.
- iPad: Universal Control state is read from notify key `user.uid.<uid>.com.apple.universalcontrol.inputstate` (bit 2 = pointer is on the remote device). The Mac learns the iPad's edge from the cursor position at that moment and stores it in UserDefaults `kvm.ipad` (only edges with no display beyond them). A PC `E` trip tries that edge, then every other free edge, and saves the one that works. The PC side and screen of the jump are `ipad_side`/`ipad_screen` in `kvm.json` (Layout tab).
- iPad trip (PC bottom edge → iPad): PC sends `E f`, Mac warps to the iPad edge and pushes until Universal Control takes over; `X` tells the PC it ended.
- Virtual display ids change on every ScreenBridge restart. Never trust a saved display id.

## Environment
- Mac `192.168.1.104`. PC `192.168.1.97`. Both LAN.
- Reach the PC: `ssh matias-pc` resolves to a Tailscale IP that times out. Use the LAN override:
  ```
  O=(-o HostName=192.168.1.97 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR)
  ssh "${O[@]}" matias-pc "<cmd>" 2>&1 | grep -vi "quantum\|vulnerable\|upgraded"
  ```
- PC shell is `cmd`; output is cp850/Spanish. `timeout` fails over ssh: delay with `ping -n 4 127.0.0.1 >nul`.
- The PC can be asleep/unreachable; check before assuming a bug.

## Build, deploy, logs
- **Mac build:** `sh mac/build.sh`. Install and restart:
  ```
  pkill -x ScreenBridge; sleep 1; rm -rf /Applications/ScreenBridge.app && ditto mac/build/ScreenBridge.app /Applications/ScreenBridge.app && open /Applications/ScreenBridge.app
  ```
- **PC build:** from a terminal on the PC (cargo fails over ssh), `cd D:\Github\screenbridge\windows` and `cargo build --release`. The app is `windows\target\release\screenbridge.exe`, the only exe to run: the old `target-dev`/`target-next` copies and the `sbrun` task (`windows\bench-run.*`, still pointing at `target-dev`) are what mixed versions up. The running exe is locked: quit it first (this closes the Mac's viewer windows).
- **Mac log:** `~/Library/Logs/ScreenBridge.log`. PC KVM log: `%APPDATA%\ScreenBridge\kvm.log` (why each link opens and closes; UTC times).
- **Stats log:** create `%APPDATA%\screenbridge\bench.txt` on the PC and per-second stats append to `bench.csv` (fps, encode ms, lost packets per display, plus a `video,` row per display: frames started/received/decoded/presented/dropped, keyframes, `K` requests, stalls, pointer presents, p50/p95/max of receive/decode/present/total time, frame arrival interval, present cadence, present→screen time and DWM mode, chunks rebuilt by FEC, LTR refreshes and `R` requests; columns in `Probe::HEADER`, `windows/src/probe.rs`), and with the local predicted pointer a `cursor,` row (pointer lag without prediction, prediction error; `cursor_bench` in `windows/src/kvm/mod.rs`). Delete `bench.txt` afterwards.
- Automated: `cargo test` in `windows/` and `linux/`, `sh linux/test-service.sh`; CI (`.github/workflows/ci.yml`) runs them and compiles all three apps on every pull request. Nothing covers the UI, video or real devices: verify those by running the app. Typecheck/build after a series of changes.

## Releases and self-update (2026-12-10, not yet live)
- Every app checks GitHub releases at start and hourly (`windows/src/update.rs` for PC + Linux, `mac/Sources/Updater.swift`). Channel: stable = normal releases, testing = pre-releases too, off. PC/Mac: Updates submenu under the version line; Linux: `update_channel` in `config.json`, restart the service to check now.
- A newer release is built from its tagged source on the machine itself (cargo / `mac/build.sh --dev`, low priority), swapped in place of the running binary (old copy kept as `*.old`, Mac: `~/Library/Caches/ScreenBridge/update/previous.app`) and restarted. Logs: `update.log` in the settings folder, Mac `~/Library/Logs/ScreenBridge-update.log`.
- A release waits while the machine is sharing, and is installed only if the new binary passes `--check`. Keep `--check` first in every `main`: print the version and exit, no side effects.
- **Testing release:** set `VERSION` to the next pre-release and add its CHANGELOG section; when that lands on `unified` and CI passes, the workflow tags and publishes it, and machines on the testing channel install it. Stable releases stay by hand and need the owner's OK.
- By hand: set `VERSION` (e.g. `0.3.0`, or `0.4.0-beta.1` for testing), commit, tag `v<VERSION>`, push the tag, `gh release create v<VERSION>` (add `--prerelease` for testing). The updater stamps the tag's version into the build, so a mismatched `VERSION` can't loop. Never downgrades.
- Hand builds report `<VERSION>-dev` and are replaced only by a higher version number. The Mac's root input helper keeps its old copy until a reboot.

## Gotchas that already cost time
- **Windows Defender** (2026-12-08) killed a fresh unsigned build seconds after it was put in the HKCU Run key (`Behavior:Win32/Persistence.A!ml`), deleted the exe and the Run entry. It died with the input on the Deck, so the cursor stayed invisible (fix: `SystemParametersInfo(SPI_SETCURSORS)`). Don't add Run entries by hand; Defender exceptions are the owner's call.
- **Port 47812 clash:** the old LaunchDaemon `com.matias.vhid-bridge` (plist still in `/Library/LaunchDaemons`) holds the port if enabled. It is now `disabled`. If mouse/keyboard/iPad stop working while screens still stream, check `pgrep -fl vhid-bridge` first. The app retries silently (no log) when the bind fails.
- Fast relaunches make macOS refuse virtual displays ("refused to create the virtual display"); a clean restart fixes it. Also happens when the built-in screen is asleep (ghost displays linger): run `caffeinate -u -t 2`, then relaunch.
- Synergy injects CGEvents without modifier flags and can fight for the mouse.
- Killing the PC app closes the Mac viewer windows.

## What a reviewer should do
The owner wants an exhaustive bug hunt to stabilise this. Start from `STATUS.md` ("Known weak spots") and `TODO.md`. Prefer reproducing from logs over guessing. Report findings with file:line, a concrete failing scenario, and a suggested minimal fix. Don't refactor for style.
