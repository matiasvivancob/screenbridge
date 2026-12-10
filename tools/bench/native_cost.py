#!/usr/bin/env python3
"""Times the tile codec's hot loops in C (native_cost.c, one thread) on real frame pairs of the 1440p clips.
Writes results/native_cost.json."""
import json, os, subprocess, time
import numpy as np
from common import DATA, RES, clip, frames
from hybrid import phase_vectors

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.path.join(DATA, "native_cost")
W, H = RES["1440"]


def pair(scene, want):
    got = {}
    prev = None
    for i, f in enumerate(frames(clip(scene, "1440"), W, H)):
        cat = np.concatenate([p.ravel() for p in f])
        if want == "changed" and prev is not None and i > 10 and not np.array_equal(cat, prev):
            return prev, cat
        if isinstance(want, int) and i == want:
            return prev, cat
        prev = cat
    raise SystemExit("no pair")


def main():
    subprocess.run(["cc", "-O2", "-march=native", "-o", BIN, os.path.join(HERE, "native_cost.c"), "-lzstd"], check=True)
    out = {}
    cases = [("typing_one_key", "typing", "changed"), ("scroll", "scroll", 61), ("drag", "drag", 61), ("video", "video", 61), ("first_frame", "idle", 0)]
    for name, scene, want in cases:
        prev, cur = pair(scene, want)
        if prev is None:
            prev = np.zeros_like(cur)
        a, b = prev[:W * H].reshape(H, W), cur[:W * H].reshape(H, W)
        t = time.perf_counter()
        vecs = []
        if name != "first_frame":  # as in hybrid.py: phase correlation over the bounding box of the changed tiles
            ch = (a != b)[:H // 64 * 64].reshape(H // 64, 64, W // 64, 64).any(axis=(1, 3))
            ys, xs = np.nonzero(ch)
            y0, y1, x0, x1 = ys.min() * 64, (ys.max() + 1) * 64, xs.min() * 64, (xs.max() + 1) * 64
            vecs = [v for v in phase_vectors(a[y0:y1, x0:x1], b[y0:y1, x0:x1]) if v != (0, 0)]
        pc_ms = (time.perf_counter() - t) * 1000
        pp, cp = os.path.join(DATA, "nc_prev.yuv"), os.path.join(DATA, "nc_cur.yuv")
        prev.tofile(pp)
        cur.tofile(cp)
        r = json.loads(subprocess.run([BIN, str(W), str(H), pp, cp] + [f"{y},{x}" for y, x in vecs], capture_output=True, text=True, check=True).stdout)
        r["vectors"] = vecs
        r["numpy_phase_corr_ms"] = round(pc_ms, 1)
        out[name] = r
        print(name, r, flush=True)
    with open(os.path.join(HERE, "results", "native_cost.json"), "w") as f:
        json.dump(out, f, indent=1)


if __name__ == "__main__":
    main()
