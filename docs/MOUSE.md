# Mouse diagnostics

Capture the PC's mouse settings, carry them to the Mac, and benchmark the motion path on both ends.

## Mac capture

Build with `sh mac/build.sh`. Install/start the build yourself when ready.
Enable logging with:

```
defaults write com.matiasvivancob.screenbridge kvm.bench -bool true
```

Move continuously for several seconds. Look for `mouse bench:` in
`~/Library/Logs/ScreenBridge.log` and read `~/Library/Logs/ScreenBridge-mouse.csv`.
Disable with the same command using `false`. Logs append; archive them between runs.

The summary reports received motion-line rate, p50/p95/max gaps in milliseconds,
gaps exceeding 16 ms (called skips), and motion-line bytes/s. Idle pauses count as
large gaps too: compare continuous strokes, not pauses. Summaries are emitted when
motion arrives after a one-second interval; there is no idle heartbeat summary.

CSV times are Mac monotonic seconds. Each row records a received valid motion line
and the first subsequent nonzero pacer submission to the HID client. Several lines
can share a submission. This is not completion of that line's paced motion:
queued earlier motion may contribute to the same submission. Zero or mutually
cancelling deltas can wait for a later nonzero submission. Turning logging off
discards pending rows. These limitations mean this CSV is only a preliminary
queue-delay probe, not proof of where a skip originated.

Neither the helper's injection time nor the final cursor event is measured.
Comparing independent PC and Mac clocks cannot establish network latency without
clock synchronization or a round-trip measurement.

## PC raw-input fix

`src/kvm.rs` admits raw motion into the accumulator only when `cfg.raw` is enabled.
Previously non-raw mode added both raw counts and Windows-accelerated deltas.
Raw packets must also contain a complete RAWINPUT.

The pending CSV buffer retains at most 10,000 lines; older unsent rows are dropped.
Run `sh tools/tests/mouse-bench.sh` for the pure percentile checks. These checks do
not exercise sockets, pacing or physical HID behavior.


## Windows profile and timing
Run `screenbridge.exe --mouse-profile` (or `schtasks /run /tn sbprofile`)
and move one mouse continuously for three seconds. The command exits after saving
`mouse-profile.json` in the ScreenBridge config directory (normally
`%APPDATA%\screenbridge`). Failure writes `mouse-profile-error.txt` and exits 1;
the previous successful profile stays intact. Capture again after changing Windows settings.
Raw statistics count nonzero relative events from all attached mice; counts/s is
summed vector length, gaps (p10/median/max) are between WM_INPUT deliveries, not hardware
timestamps. `devices` lists each raw-input device path (`HID#VID_xxxx&PID_xxxx…`) with its
event count, so a 125 Hz result can be tied to one mouse. The capture and the remote flush
loop opt out of Windows 11 timer coalescing (`PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`
plus `timeBeginPeriod(1)`); without it a hidden-window process sleeps in 15.6 ms steps.

Finding (2026-11-19): both Razer mice (Naga Trinity 0x0067, Naga Pro 0x008F), on different
USB hubs and root hubs, deliver exactly 125 events/s (gap median 8.1 ms) regardless of the
Synapse polling setting (500 or 1000 Hz) and of the timer opt-out. The cadence is set on
the PC before ScreenBridge sees the events (Synapse 4 / Razer driver / USB path), not by
the app or the network. The Mac `MovePacer` now spreads each delta over the measured
arrival gap (2 ms ticks, 1–4 ticks) instead of a fixed 6 ms, removing a 2 ms stall per packet.

Each crossing sends the cached profile after `e` (also after `E`), with current
raw/gain settings. Mac saves `kvm.pcMouse`, logs validated profile fields compactly
when changed, and applies it immediately and at launch. No profile keeps old behavior.
The mapping disables Mac acceleration and applies Windows speed in `kvm.gain` or
in the virtual device's linear scale if supported, undoing PC gain. Non-raw mode already includes Windows scaling. Precision uses an
average curve slope over 0–40 counts, assumes 96 DPI, and cannot reproduce dynamic
Windows acceleration exactly. Physical counts-to-points still needs hardware validation.

Create `bench.txt` in the PC config directory to append tagged rows to `bench.csv`:
`mouse,time_ms,hook_events_s,hook_to_next_motion_write_p50_ms,max_ms,send_gap_p50_ms,max_ms,bytes_s`.
Rows arrive about once a second; bytes include all KVM writes. Latency pairs pending
physical LL mouse hooks with the next successful motion write, not an exact packet
identity (especially in raw mode). Gaps cover motion writes within each interval.
Remove `bench.txt` to stop. Existing viewer rows and Mac probe remain available.
No clipboard contents are recorded. No new crate features or dependencies.

## Predicted pointer while driving the Mac

The PC draws new moves immediately. The Mac checks its virtual mouse (`16C0:27DA`)
at entry and every 50 ms during control. On hardware without linear scaling it
expects `HIDMouseAcceleration = -65536` (−1 in 16.16 fixed point). It reads back
the setting and retries through the alternate acceleration key if needed. Look
for `pointer: virtual HID restored` or `write did not stick` in the Mac log, at
most once per five seconds. A writer such as LinearMouse can still change the
setting between checks. No other app is stopped or reconfigured.

The Mac checks movement and drag events against the sampled cursor position.
One PC line can take several steps. The count waits for the last step and the
report subtracts the part already visible, so replaying the whole line works
on older viewers too. A step with no movement or event expires after 12 ms.
Update both ends together for the best results at edges. A beta.10 PC can
mistake motion blocked at an edge for a slower mouse.
See [cursor state v2](PROTOCOL.md#local-predicted-pointer-cursor-state-v2).

With `bench.txt`, compare the first seconds of several crossings with the rest
of each stroke. The `cursor,` rows show `acked`, `lag` (ms until the report),
`jump` (prediction error in Mac points), each timing or distance as p50/p95/max,
then `corr0..3` (gain correction at lengths 2, 6, 15 and 30 counts per move).
Values near 1 mean the advertised speed fits. Check slow drags, fast reversals
and pushing into a corner. The new timing and acceleration checks have not
yet been tested on a real Mac.
