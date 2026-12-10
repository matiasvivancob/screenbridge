# vtbench: how fast can the Mac's hardware encoder really return a frame?

The app logs about 7 ms per frame for HEVC encoding (9.5 ms with low-latency rate control on). An earlier quick test with
made-up frames got 1.7 ms. vtbench measures the encoder alone on this Mac, changing one thing at a time, to find the
real lower limit and what causes the gap.

## Build and run (on the Mac)

```sh
cd ~/path/to/screenbridge          # any checkout that has tools/vtbench
sh tools/vtbench/build.sh          # needs Xcode Command Line Tools; makes tools/vtbench/vtbench
pkill -x ScreenBridge              # recommended: the app's encoders share the same hardware
tools/vtbench/vtbench --quick      # ~30 s smoke test
tools/vtbench/vtbench              # full run, ~2.5 min, writes ./vtbench.csv
tools/vtbench/vtbench --only=S --sck   # real screen-capture frames (needs Screen Recording permission, see below)
```

Options: `--quick`, `--only=ABCDEFS` (pick phases), `--frames=N` (measured frames per case, default 60),
`--sck` (add phase S), `--h264`, `--csv=PATH`.

Plug the Mac into power and leave it alone while it runs. The first lines print the model, macOS version, thermal
state and Low Power Mode, and warn if ScreenBridge is running. Running it once with ScreenBridge streaming is also a
valid test (it shows how much the app's own sessions slow the encoder down), but label that run.

Phase S captures the main display with ScreenCaptureKit, the same way the app does. The app that starts vtbench
(Terminal, or whatever runs the remote session) needs Screen Recording permission. Without it, phase S prints an error
and the other phases still run. During the two 3-5 s "live" steps, move a window or scroll something so frames arrive.

## What each phase does

Unless a row says otherwise, the settings match what `mac/Sources/Display/Screen.swift` uses today with the owner's
prefs: HEVC Main, hardware only, RealTime on, frame reordering off, 30 Mbps, 60 fps expected, no periodic
keyframes, power efficiency off, `MaxFrameDelayCount` 0, low-latency rate control **off**. Timestamps count up by
1/60 s per frame, like the app. Each frame comes from a fresh buffer in a `CVPixelBufferPool` backed by IOSurface,
like capture. A frame's latency is measured from just before `VTCompressionSessionEncodeFrame` to the moment the output
callback starts, which is the same span the app's `enc` number covers.

| Phase | Question |
|---|---|
| A | Do pixel format (420v = what the app asks capture for, 420f, BGRA), content (static, typing, scrolling, full noise) or resolution (1440p, 1080p) change latency at a steady 60 fps? |
| B | Latency with no timing at all (`serial`: the next frame is sent only after the previous one is back) and top throughput (`flood`, at most 3 frames queued). |
| C | Each setting changed on its own: low-latency rate control, RealTime off or unset, `MaxFrameDelayCount` unset, speed priority, reordering unset, ExpectedFrameRate unset or 120, 10 or 60 Mbps, quality-based instead of a bitrate, power efficiency, `CompleteFrames` after every frame, `ForceKeyFrame=false` on every frame, sending thread at default/utility priority, the encoder's own buffer pool, colour tags (BT.709, and Display P3 frames into a BT.709 session), 4 or 12 ms of work inside the output callback (the app sends the frame from there), 8 busy CPU threads, H.264. |
| D | Frames that arrive like a real desktop (bursts, stutters, pauses up to 1 s) with three timestamp styles: `count` (+1/60 s per frame, the app), `slot` (real elapsed time rounded to 1/60 s), `wall` (host clock). `after-pause` rows are only the frames after a pause of 100 ms or more. |
| E | Idle gaps: latency of the 1st and 2nd frame after 0, 50, 200 and 1000 ms with no frames. Tests whether the encoder slows down (power saving) when idle. |
| F | Several sessions at once like the app (2560x1440 + two 1920x1080): frames sent at the same instant (`aligned`, like displays refreshing together) or a third of a frame apart (`staggered`). One row per session. |
| S | Real ScreenCaptureKit frames (main display scaled to 2560x1440, 420v, like the app): encoded straight from capture's surface vs copied into our own buffer, live and with the same picture repeated at 60 fps. Also prints capture's buffer format, row stride and colour tags. |

## Reading the output

One line per case (the same goes to the CSV):

```
ph setting         res   fmt  content drive       pts   sess   n    p50    p95    max    key  call    fps    KB/f  notes
C  prod            1440p 420v scroll  60fps       count 1     60   1.80   2.10   2.60   6.10  0.12   60.0    35.2
```

- `p50/p95/max`: frame latency in ms over the measured frames (warm-up frames excluded).
- `key`: the first frame of the session, which is always a keyframe (`-` if not reported).
- `call`: time spent inside `EncodeFrame` itself. A large value means the call blocks.
- `fps`: frames per second actually achieved (for `flood` this is the throughput limit).
- `KB/f`: average compressed size of a frame.
- `notes`: rejected properties (`...-rejected`), `encoder=SOFTWARE` (no hardware encoder), `lateN` (frames that
  could not be prepared in time, so the cadence slipped), dropped frames, errors with their OSStatus.

The run ends with a summary that puts the key numbers side by side.

## What each result would mean for the app

| If... | then the 7 ms comes from... | change in the app |
|---|---|---|
| E: the 1st frame after 200-1000 ms idle is much slower than after 0 ms | the encoder powering down between desktop frames | keep it busy during pauses (re-encode `last` every ~16-33 ms and throw the output away), or accept the cost only on the first frame |
| D: `count` is slow and `slot`/`wall` fast (or the reverse) | timestamps that don't match real arrival times | use that timestamp style in `Screen.encode` |
| F: the 1440p session is slower when the 1080p ones send at the same moment | displays competing for the one media engine | stagger the displays' encodes, or lower the rate of displays that aren't in use |
| C: `cb-work-*` raises latency of following frames | sending from the encoder's output thread delays the next frame's output | hand the bytes to a separate send queue in `shipVT` |
| C: `cpu-load-8` is much slower | thread scheduling under the Mac's usual load | (the encoder itself is fine; reduce other load or raise priorities) |
| S: live/repeat `direct` slower than `copy`, or `copy+att` slower than `copy` | capture's surfaces or colour tags make VideoToolbox convert each frame | copy into our own pool buffer, or set the session's colour properties to match capture's tags |
| A/C: one setting or format is clearly faster on its own | that setting | change the default |
| nothing here comes close to 7 ms, and S `direct` is also fast | something in the app outside the encoder | time each step of `stream(_:didOutputSampleBuffer:)` → `encode` → callback in the app itself |
