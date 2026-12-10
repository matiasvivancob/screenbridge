#!/bin/sh
# Reproduces tools/bench/RESULTS.md numbers. Needs ffmpeg (libx265, libx264), python3 with numpy scipy pillow zstandard,
# a C compiler and libzstd. Clips and encodes go to $BENCHDATA (default /home/user/benchdata), ~2 GB.
set -e
cd "$(dirname "$0")"
python3 synth.py                                   # 10 clips: 5 scenes x 1440p/1080p, 60 fps, 3 s
JOBS=4 python3 bench_hevc.py base sweep scale fps scaleqp fpsqp # x265/x264 baselines (~40 min on 4 cores)
for res in 1440 1080; do
  for s in idle typing scroll drag video; do
    python3 hybrid.py $s $res inf 2>/dev/null       # tile codec, lossless + motion only
    python3 hybrid.py $s $res 1.0 2>/dev/null       # tile codec, lossy HEVC layer above 1 bit/pixel
  done
done
python3 native_cost.py                             # C timing of the tile codec's hot loops
python3 report.py > results/tables.md
