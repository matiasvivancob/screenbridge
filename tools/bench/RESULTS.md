# Bandwidth and latency benchmark (2026-12-10)

Question from the owner: can the stream be made "5x faster and 5x more efficient" (send only changed pixels, compress,
send nothing for idle screens, lower resolution or frame rate for monitors not in use, even a new codec)? This folder
measures each idea on reproducible clips and states where the ceiling is.

**What these numbers are.** Everything ran in a Linux container (4 vCPU Xeon 2.3 GHz). The encoder is **x265/x264 in
software, a stand-in for VideoToolbox (VT)**, with VT-like low-delay settings: no B-frames, no lookahead, one frame
thread, one keyframe at the start and none after. VT's rate control, motion search and efficiency are different, so
treat absolute Mbps as *proxies*; the comparisons between ideas on the same encoder are what this proves. The clips are
synthetic (rendered desktop, DejaVu fonts, 4:2:0 like the real capture), not screen recordings of the owner's Mac.
"Text PSNR" is PSNR on pixels at sharp luma edges (text and UI lines), where blur shows first; 99 = bit-exact.
Full tables: [`results/tables.md`](results/tables.md); raw data: `results/*.json*`.

## Clips (`synth.py`, deterministic, 2560x1440 and 1920x1080, 60 fps, 3 s)

| clip | what changes |
|---|---|
| idle | nothing (desktop with a browser and an editor window) |
| typing | ~8 characters/s typed into the editor, caret blinking every 500 ms |
| scroll | full-screen code editor scrolling 12 px/frame at 1440p (720 px/s), 9 px/frame at 1080p |
| drag | a browser-like window dragged across the wallpaper, ~7 px/frame |
| video | game-like: camera pan + zoom over detailed terrain, clouds, sprites, sensor grain (worst case: grain can't be compressed) |

## 1. Baseline: what HEVC does with each clip (2560x1440)

| clip | encoder | Mbps used (after 1st frame) | keyframe KB | p95 frame KB | max P-frame KB | text PSNR | worst-frame text PSNR | SSIM-Y |
|---|---|---|---|---|---|---|---|---|
| idle | x265 ABR 30 (VT proxy) | 2.84 | 225 | 44 | 149 | 49.2 | 32.1 | 0.9988 |
| idle | x265 CRF 22 | 0.20 | 403 | 0.2 | 24 | 43.7 | 42.4 | 0.9970 |
| typing | x265 ABR 30 | 2.41 | 208 | 32 | 129 | 50.2 | 33.2 | 0.9990 |
| typing | x265 CRF 22 | 0.20 | 342 | 0.7 | 17 | 43.8 | 42.5 | 0.9975 |
| scroll | x265 ABR 30 | 7.14 | 162 | 29 | 69 | 50.3 | 34.6 | 0.9995 |
| scroll | x265 CRF 22 | 2.26 | 253 | 6.6 | 8 | 38.8 | 37.8 | 0.9965 |
| drag | x265 ABR 30 | 6.26 | 138 | 26 | 122 | 51.6 | 34.6 | 0.9992 |
| drag | x265 CRF 22 | 0.61 | 209 | 2.3 | 7.5 | 44.7 | 42.6 | 0.9981 |
| video | x265 ABR 30 | 29.81 | 64 | 93 | 186 | 36.9 | 35.5 | 0.8991 |
| video | x265 CRF 22 | 3.74 | 441 | 9.5 | 10 | 34.3 | 32.4 | 0.8951 |

(1080p, superfast, a 2-frame VBV and x264 rows are in `results/tables.md`. x264 ultrafast at ABR 30 used 0.7-2.7x
x265's bytes depending on the clip, at slightly higher PSNR.)

What it shows:
- **Desktop content uses 0.2-7 Mbps; only full-screen motion uses the 30 Mbps.** The bitrate setting is a cap on
  bursts, not an average.
- With a fixed average (ABR), the first frames after a big change are starved: the keyframe's text is at 32-35 dB
  (visibly soft) and sharpens over the next ~second. That "fade in" is the cost of the rate control, not of HEVC.
- The video clip's PSNR stops improving above ~4 Mbps because sensor grain can't be coded. Real games without grain
  will need more than this clip suggests at the same PSNR; don't read 3.7 Mbps as enough for games.

## 2. "Send only the changed pixels": does HEVC already do it?

Mostly yes. An unchanged 64x64 area costs HEVC a skip flag: on the typing clip at CRF 22 a frame with one new character
is 0.2-0.7 KB. What HEVC doesn't do is keep the changed pixels *exact* (text PSNR 44 dB at CRF 22, 50 dB at ABR 30).

**Idle frames.** A source frame identical to the previous one:

| clip (1440p) | unchanged frames | x265 ABR 30 bytes spent on them | x265 CRF 22 bytes spent on them |
|---|---|---|---|
| idle | 179/180 | 1035 KB (82% of the clip) | 72 KB (15%) |
| typing | 152/180 | 826 KB (76%) | 59 KB (14%) |

With an average-bitrate target the encoder spends unchanged frames "polishing" the picture. **ScreenCaptureKit
(Mac) and PipeWire (Linux sender) already deliver no frame when nothing changed**, and the Mac drops a minimized
viewer's display to 1 fps without encoding (`V0`). So idle suppression already exists in both senders: nothing to gain
there. (The Linux sender checked: `pipewiresrc keepalive-time` defaults to 0, i.e. no repeated frames.)

## 3. A new codec: tile codec prototype (`hybrid.py`, `native_cost.c`)

Design, per 64x64 tile of each 4:2:0 frame: **skip** if unchanged (0 bytes; a frame with no changed tile is not sent);
**copy** with a motion vector if the tile equals the decoder's previous picture moved by a vector found by phase
correlation of the changed area (scroll, window drag); otherwise **lossless** (LOCO-I median prediction or a residual
against the moved/previous picture, zstd level 1, smallest wins); in the hybrid variant a tile whose lossless cost
exceeds T = 1 bit/pixel goes to an **HEVC layer** (x265 ultrafast CRF 22, fed only when one of its tiles changed) and
is re-sent losslessly after it has been still for 100 ms (**refinement**, ≤96 KB per frame). The decoder is simulated
separately from the encoder and checked against the source.

| clip 1440p | codec | Mbps (after 1st frame) | 1st frame KB | p95 KB | max KB | zero-byte frames | text PSNR |
|---|---|---|---|---|---|---|---|
| idle | HEVC ABR 30 / CRF 22 | 2.84 / 0.20 | 225 / 403 | 44 / 0.2 | 149 / 24 | - | 49.2 / 43.7 |
| idle | **tile, lossless** | **0.00** | 437 | 0 | 0 | 179/179 | **exact** |
| typing | HEVC ABR 30 / CRF 22 | 2.41 / 0.20 | 208 / 342 | 32 / 0.7 | 129 / 18 | - | 50.2 / 43.8 |
| typing | **tile, lossless** | **0.01** | 390 | 0.2 | 0.3 | 152/179 | **exact** |
| scroll (12 px, even) | HEVC ABR 30 / CRF 22 | 7.14 / 2.26 | 163 / 253 | 30 / 6.6 | 69 / 8 | - | 50.3 / 38.8 |
| scroll (12 px, even) | **tile, lossless** | **4.84** | 213 | 12.2 | 13.9 | 0 | **exact** |
| scroll 1080p (9 px, odd) | HEVC ABR 30 / CRF 22 | 20.2 / 2.43 | 132 / 155 | 48 / 7 | 55 / 8 | - | 54.2 / 40.0 |
| scroll 1080p (9 px, odd) | tile, lossless | 21.6 | 137 | 47 | 48 | 0 | exact |
| drag (7 px, odd) | HEVC ABR 30 / CRF 22 | 6.26 / 0.61 | 138 / 210 | 27 / 2.3 | 122 / 7.5 | - | 51.6 / 44.7 |
| drag (7 px, odd) | tile, lossless | 10.5 | 419 | 28 | 32 | 0 | exact |
| drag | tile hybrid (T=1) | 11.7 | 427 | 30 | 85 | 0 | 43.0 |
| video | HEVC ABR 30 / CRF 22 | 29.8 / 3.74 | 64 / 441 | 93 / 9.5 | 186 / 10 | - | 36.9 / 34.3 |
| video | tile, lossless | 1107 | 2267 | 2262 | 2267 | 0 | exact |
| video | tile hybrid (T=1) | 4.22 | 442 | 10.6 | 11.1 | 0 | 34.4 |

Speed of the hot loops in C, one thread, this 2.3 GHz Xeon (an M1 Pro performance core is roughly as fast or faster),
on real 1440p frame pairs, decoded output checked bit-exact:

| 1440p frame | skip / copy / lossless tiles | frame KB | encode ms | decode ms | motion search (numpy FFT; not in C) |
|---|---|---|---|---|---|
| one key typed | 878 / 0 / 2 | 1.0 | 0.97 | 0.45 | 3.5 ms |
| scroll | 696 / 176 / 8 | 8.3 | 1.99 | 1.30 | 20 ms |
| window drag | 749 / 98 / 33 | 17.8 | 2.14 | 1.43 | 35 ms |
| first frame (everything new) | 0 / 0 / 880 | 427 | 17.1 | 19.3 | - |
| video (all tiles lossless) | 0 / 0 / 880 | 2195 | 39.5 | 44.2 | 52 ms |

The motion search is the expensive part in the prototype (numpy FFT over the changed area). Native options: an FFT
library on a downscaled area (~2-5 ms estimated, not measured) or row hashes for vertical scroll (≪1 ms; this is what
remote-desktop codecs do). With that, a native encoder for desktop frames is **~1-3 ms per frame on one core plus
motion search**, versus ~7 ms for the Mac's hardware HEVC, and the tiles are independent, so they can be sent as soon
as each is done (sub-frame latency) and encoded on several cores. The Python prototype itself runs 4-460 ms per frame
and is not a speed measurement.

**Verdict on the new codec (confidence: medium-high for the direction, low for the exact numbers):**
- **Wins clearly on typing, editing, UI changes and still screens**: bit-exact text instead of 44-50 dB, steady state
  ~0 bytes, and each change is a tiny frame (0.2 KB instead of HEVC's 32 KB p95), so it serializes in microseconds.
  This is the large majority of desktop time.
- **Ties or wins on scrolling by an even number of pixels** (4.8 Mbps exact vs 7.1 Mbps at 50 dB).
- **Loses on odd-pixel moves in 4:2:0**: scrolling 9 px or dragging 7 px shifts chroma by half a sample, which can't be
  copied, and the chroma residual costs more than HEVC's whole frame (drag: 10.5 vs 6.3 Mbps). Real scrolls and drags
  move by arbitrary amounts, so half of them hit this. **Fix: capture BGRA/4:4:4** (ScreenCaptureKit can) so moves
  copy exactly; that also gives sharp coloured text, which HEVC Main 4:2:0 never can. Not measured here.
- **Uncovered textured background** (behind a dragged window) is expensive to send losslessly; that belongs in the
  HEVC layer, then refined.
- **Video/games: no gain**. The hybrid passes them to HEVC and pays ~13% overhead (padding, tile bookkeeping).
  Lossless video is 1.1 Gbps: impossible.
- **First frame / big changes are ~2x larger** than HEVC's keyframe (427 vs 225 KB) if sent losslessly at once.
  A real version would send them lossy first and refine.
- The cost-threshold policy (T) is the wrong switch: on idle/typing it sent the wallpaper twice (lossy, then exact)
  for nothing. The right policy is **"HEVC for tiles that keep changing, lossless for everything that changed once or
  stopped"**.
- The PC would need a new decoder (CPU: ~1-2 ms per desktop frame measured above, or a GPU shader), the Mac a new
  encoder and the protocol a new codec id. That is weeks of work and a new source of bugs; the gain is quality and
  latency on desktop content, not bandwidth (desktop bandwidth is already small).

## 4. Lower resolution for monitors not in use (`scaleqp`)

Encode at 0.75x/0.5x (x265 ultrafast, constant QP 24), decode, upscale back (bicubic), compare with the source:

| clip | scale | Mbps (after 1st frame) | total bytes vs native | text PSNR | SSIM-Y |
|---|---|---|---|---|---|
| typing | 1.0 / 0.75 / 0.5 | 0.10 / 0.07 / 0.05 | 100% / 57% / 30% | 40.4 / **19.6** / **15.4** | 0.996 / 0.976 / 0.948 |
| scroll | 1.0 / 0.75 / 0.5 | 2.09 / 1.53 / 0.71 | 100% / 69% / 33% | 36.8 / 21.1 / 17.3 | 0.995 / 0.981 / 0.957 |
| drag | 1.0 / 0.75 / 0.5 | 0.27 / **22.3** / **5.7** | 100% / **2828%** / **738%** | 40.5 / 18.4 / 14.8 | 0.997 / 0.979 / 0.963 |
| video | 1.0 / 0.75 / 0.5 | 15.0 / 4.6 / 2.0 | 100% / 30% / 13% | 36.1 / 26.2 / 23.3 | 0.896 / 0.892 / 0.890 |

- On desktop content scaling saves bytes of almost nothing (0.1 → 0.05 Mbps) and makes text unreadable (15-20 dB).
- **It can backfire badly**: a window moving 7 px becomes 5.25 px at 0.75x; every frame lands on a different
  sub-pixel phase of resampled text and motion prediction fails (28x more bytes).
- Only natural video benefits (3-7x fewer bytes, PSNR-Y nearly unchanged because the clip's detail is grain).
- **Recommendation: don't downscale desktop monitors.** If anything, only for a monitor showing a full-screen video.

## 5. Frame-rate cap for monitors not in use (`fpsqp`, constant QP 24)

| clip | 60 fps Mbps | 30 fps | 15 fps |
|---|---|---|---|
| idle | 0.08 | 0.04 (49%) | 0.02 (25%) |
| typing | 0.10 | 0.06 (59%) | 0.04 (39%) |
| scroll | 2.09 | 1.74 (83%) | **20.7 (991%)** |
| drag | 0.27 | 0.27 (97%) | 0.47 (173%) |
| video | 15.0 | 8.0 (53%) | 4.3 (28%) |

- Idle/typing savings are of bytes the real capture never sends (it delivers only changed frames).
- **Desktop motion costs bytes per pixel moved, not per frame**: halving the rate barely helps, and at 15 fps a 48 px
  per-frame scroll exceeds the fast encoder's motion search, so frames become intra-coded (10x the bytes). Hardware
  encoders have limited search ranges too.
- Video halves at 30 fps. Lower rates also add up to 33-67 ms of judder (the "as shown" PSNR in `tables.md`).
- **Recommendation**: a 30 fps cap for non-active monitors helps only when they show video; not worth a feature for
  desktop use. The Mac already drops minimized viewers to 1 fps without encoding.

## 6. Bitrate for "visually lossless" text, and the default bitrate

x265 ultrafast, typing / scroll clip at 1440p (more in `tables.md`):

| target | typing: Mbps used, text PSNR, worst frame | scroll: Mbps used, text PSNR, worst frame |
|---|---|---|
| ABR 4 | 1.8, 29.6, 17.2 | 2.5, 29.9, 18.6 |
| ABR 8 | 2.5, 36.5, 21.8 | 4.2, 36.4, 22.9 |
| ABR 15 | 2.9, 43.5, 27.3 | 6.4, 43.4, 28.5 |
| ABR 30 (default) | 2.4, 50.2, 33.2 | 7.1, 50.3, 34.6 |
| ABR 60 | 1.8, 55.0, 39.3 | 7.1, 54.9, 40.8 |
| CRF 14 | 0.2, 51.0, 49.9 | 3.5, 46.6, 45.5 |

- Assuming text looks sharp from ~45 dB text PSNR (SSIM ≥ 0.998; not checked by eye). The average stays far below the target at every
  setting; the **target only limits how blurry the first frames after a change are** (worst-frame column: 33 dB at 30
  Mbps, 27 at 15). Lowering the default would save little and make every big change "fade in" longer. **Keep 30 Mbps
  for active desktops.** A quality-targeted mode (constant quality with a burst cap) is what desktop content wants;
  VT's `kVTCompressionPropertyKey_Quality` + `DataRateLimits` would be the VT equivalent (not tested on the Mac).
- **The real bandwidth problem is the 10/100 dongle**: three displays at 30 Mbps each is 90 Mbps of video, plus 6%
  UDP/IP/Ethernet overhead = ~96 Mbps on a link that carries ~95. Whenever all three move at once (video, a game,
  dragging across screens) the link saturates and packets queue or drop; this matches the "lost packets" in
  `STATUS.md`. With the 100 Mbit dongle, keep the sum ≤ ~75 Mbps (e.g. 30 + 20 + 20), or use gigabit.

## 7. Wire time of a frame (serialization)

x265 ABR 30 proxy, 1440p, with 6.2% header overhead per 1200-byte chunk:

| frame | KB | ms at 100 Mbit/s | ms at 1 Gbit/s |
|---|---|---|---|
| keyframe (typing) | 208 | **18.1** | 1.8 |
| largest P-frame (typing) | 129 | 11.2 | 1.1 |
| p95 scroll frame | 30 | 2.6 | 0.26 |
| average video frame (30 Mbps) | 62 | 5.4 | 0.54 |
| largest video frame | 186 | 16.2 | 1.6 |
| tile codec: typing frame | 0.2-0.3 | 0.03 | 0.003 |

On the 100 Mbit dongle a large frame adds as much delay as a whole extra refresh; on gigabit it is ~1-2 ms. **A
gigabit adapter is the cheapest latency win available** (10x on this term, and it removes the saturation above).

## 8. Latency floor at 60 Hz, and why "5x faster" is not possible at 60 Hz

Average glass-to-glass for a change on a Mac virtual display shown on the PC (ms):

| stage | floor (best possible) | plausible today | source |
|---|---|---|---|
| change → next composited frame captured | 8.3 (half of 16.7) | 8.3 | 60 Hz virtual display |
| encode (VT HEVC) | 7 | 7-9.5, 11-14 when loaded | `STATUS.md` 2026-11-15, `CODECS.md` |
| serialization | 0.3 (gigabit, typical frame) | 2.6 typical, 11-18 large frames (100 Mbit) | section 7 |
| network + stacks one way | 0.5 | ~0.85 (half the 1.7 ms ping) | `STATUS.md` |
| reassembly + decode | 0.3 | 0.3 | `CODECS.md` (GPU decode 0.1-0.3) |
| present: wait for flip | 0 (tearing allowed) | 0-8.3 (0 if the flip really tears) | viewer uses flip model + tearing |
| scanout to the changed pixel | 8.3 (half a refresh) | 8.3 | 60 Hz PC monitor |
| **total** | **~25** | **~28-38 typical, 40-55 with a large frame** | |

- A local 60 Hz monitor on the Mac itself has ~16.7 ms of the same capture-wait + scanout. **The stream adds ~8 ms
  at best** (encode + wire + decode), today ~12-20 ms typical.
- **5x faster than ~35 ms is ~7 ms**, below the 16.7 ms that the 60 Hz capture and scanout alone take even with zero
  encode, network and decode. At 60 Hz it is physically impossible, for any codec.
- What it would take: 240 Hz end to end (virtual display, capture and the PC monitor: capture wait + scanout drop to
  ~4 ms), tearing presentation, gigabit, and sub-frame streaming (send each slice or tile as soon as it is encoded and
  decode it as it arrives) so encode + wire overlap to ~1-2 ms. Floor ≈ 4 + 2 + 0.5 + 0.5 ≈ 7-8 ms. VT returns whole
  frames, so sub-frame streaming needs a codec like the tile codec above, at least for desktop content. 240 Hz virtual
  displays and capture are untested (`STATUS.md`: 120 fps on the 1440p display "felt same or worse", cause unknown).
- **Realistically reachable now (~2x)**: gigabit adapter (−2 to −17 ms), confirm the PC present really tears (−0 to
  −8 ms), keep encode at ~7 ms (`enc.llrc` false), keep the three bitrates under the link. That takes a typical
  35-50 ms down to ~25-28 ms.

## 9. "5x more efficient": where it is and isn't possible

| content | best idea measured | bytes vs today's 30 Mbps ABR proxy | quality |
|---|---|---|---|
| still screen | already 0 (capture sends nothing) | already ~0 | - |
| typing / UI changes | tile codec | **>100x fewer** (2.4 → 0.01 Mbps) | exact vs 50 dB |
| scroll (even px) | tile codec | 1.5x fewer | exact vs 50 dB |
| scroll / drag (odd px, 4:2:0) | HEVC | tile codec is 1.1-1.7x *worse* | |
| full-screen video / game | HEVC (or AV1) | no codec here does 5x at equal quality | |

So: 5x (and much more) fewer bytes is real for typing and UI work, where bytes were already tiny; for video it is not
available from any codec measured. Lower resolution and frame rate don't help desktop content and can multiply bytes.

## Reproduce

```sh
sh tools/bench/run_all.sh     # ~1.5 h on 4 cores; clips and encodes go to $BENCHDATA (default /home/user/benchdata, ~2 GB)
```

Files: `synth.py` (clips), `common.py` (decode + metrics), `bench_hevc.py` (x265/x264 jobs), `hybrid.py` (tile codec
prototype), `native_cost.c/.py` (C timing), `report.py` (tables → `results/tables.md`).

## Not verified

- Every HEVC number is x265, not VideoToolbox; VT is probably less efficient per bit and its rate control differs.
- No VMAF (not packaged here); text quality is PSNR on edge pixels plus SSIM.
- Synthetic clips; real macOS text rendering, subpixel scrolling and wallpapers will differ.
- The tile codec in 4:4:4, its "changing-tiles-to-HEVC" policy, lossy-first keyframes, and native motion search were
  designed but not measured.
- The latency table is arithmetic from measured parts, not an end-to-end measurement.
