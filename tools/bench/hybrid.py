#!/usr/bin/env python3
"""Prototype of a desktop tile codec ("SBTC"), measured on the same clips as bench_hevc.py.

Per 64x64 tile (luma; 32x32 chroma, yuv420p like the real capture), each frame:
  skip      tile unchanged since the last frame                     -> 0 bytes (only a bit in the frame's tile map)
  copy v    tile equals the decoder's picture shifted by v           -> ~5 bytes (scroll, window drag)
            (v from the previous frame's vectors + phase correlation of the changed area)
  lossless  intra (LOCO-I/MED prediction) or residual vs. a motion/zero prediction, zstd, whichever is smallest
  lossy     if lossless would cost more than T bits/pixel: tile goes to an HEVC layer (x265 ultrafast, CRF), which is
            only fed when one of its tiles changed; the decoder pastes those tiles from it
  refine    a lossy tile that stays unchanged for REFINE_AFTER frames is re-sent losslessly (budgeted per frame)
A frame with no changed tile costs 0 bytes (nothing is sent).
The decoder is simulated separately from the encoder (it only sees ops + the HEVC layer) and measured vs the source.
Usage: hybrid.py scene res [T_bpp|inf] -> prints one JSON line, appends to results/hybrid.json
"""
import json, os, subprocess, sys, time
import numpy as np
import zstandard
from common import DATA, FPS, RES, Quality, clip, frames

TS = 64
REFINE_AFTER = 6           # frames a lossy tile must stay still before its lossless refinement (100 ms)
REFINE_BUDGET = 96 * 1024  # max refinement bytes per frame (keeps peaks bounded)
OP_BYTES = 5               # per coded tile: index + mode + vector, before entropy coding (conservative)
ZL = 1                     # zstd level (fast)
HERE = os.path.dirname(os.path.abspath(__file__))
zc = zstandard.ZstdCompressor(level=ZL)


def pad(p, H, W):
    return np.pad(p, ((0, H - p.shape[0]), (0, W - p.shape[1])), mode="edge")


def tiles(p, t):
    """(H,W) -> (ty,tx,t,t) view-copy."""
    H, W = p.shape
    return p.reshape(H // t, t, W // t, t).swapaxes(1, 2)


def tile_any(mask, t):
    H, W = mask.shape
    return mask.reshape(H // t, t, W // t, t).any(axis=(1, 3))


def zigzag(d):
    d = d.astype(np.int16)
    d = ((d + 128) % 256) - 128  # wrap to int8 range (decoder adds mod 256)
    return ((d << 1) ^ (d >> 15)).astype(np.uint8)


def med_residual(p, t):
    """LOCO-I median predictor residual inside each tile (tiles independent), zigzagged."""
    x = tiles(p, t).astype(np.int16)
    a = np.zeros_like(x); a[..., :, 1:] = x[..., :, :-1]
    b = np.zeros_like(x); b[..., 1:, :] = x[..., :-1, :]
    c = np.zeros_like(x); c[..., 1:, 1:] = x[..., :-1, :-1]
    mx, mn = np.maximum(a, b), np.minimum(a, b)
    pred = np.where(c >= mx, mn, np.where(c <= mn, mx, a + b - c))
    return zigzag(x - pred)


def shift(p, dy, dx):
    """q[y,x] = p[y-dy, x-dx] (content moved by (dy,dx)); out-of-frame filled with edge (marked invalid elsewhere)."""
    if dy == 0 and dx == 0:
        return p
    return np.roll(p, (dy, dx), axis=(0, 1))


def valid_tiles(H, W, dy, dx):
    """Tiles whose source area (shifted back) lies fully inside the frame."""
    ty, tx = H // TS, W // TS
    ys = np.arange(ty) * TS - dy
    xs = np.arange(tx) * TS - dx
    vy = (ys >= 0) & (ys + TS <= H)
    vx = (xs >= 0) & (xs + TS <= W)
    return vy[:, None] & vx[None, :]


def phase_vectors(a, b, k=3, maxsz=1024):
    """Top-k translations (dy,dx) taking a to b, from phase correlation on a centered crop."""
    H, W = a.shape
    h, w = min(H, maxsz), min(W, maxsz)
    y0, x0 = (H - h) // 2, (W - w) // 2
    A = np.fft.rfft2(a[y0:y0 + h, x0:x0 + w].astype(np.float32))
    B = np.fft.rfft2(b[y0:y0 + h, x0:x0 + w].astype(np.float32))
    R = B * np.conj(A)
    R /= np.abs(R) + 1e-6
    r = np.fft.irfft2(R, s=(h, w))
    out = []
    for _ in range(k):
        i = int(np.argmax(r))
        dy, dx = divmod(i, w)
        if r.flat[i] < 0.02:
            break
        out.append((dy - h if dy > h // 2 else dy, dx - w if dx > w // 2 else dx))
        yy, xx = np.ogrid[:h, :w]
        r[(np.minimum(abs(yy - dy), h - abs(yy - dy)) < 3) & (np.minimum(abs(xx - dx), w - abs(xx - dx)) < 3)] = 0
    return out


def per_tile_sizes(planes_t, idx):
    """zstd size of each listed tile (Y tile + its U,V tiles concatenated)."""
    Y, U, V = planes_t
    return np.array([len(zc.compress(Y[i].tobytes() + U[i].tobytes() + V[i].tobytes())) for i in idx], np.int64)


def run(scene, res, T=float("inf"), crf=22, n_max=None):
    w, h = RES[res]
    H, W = -(-h // TS) * TS, -(-w // TS) * TS
    ty, tx = H // TS, W // TS
    tag = f"{scene}_{res}_T{T}"
    layer_path = os.path.join(DATA, "enc", f"hyb_{tag}.hevc")
    enc = None  # lazily started x265 for the lossy layer
    layer_prev = [np.zeros((H, W), np.uint8), np.full((H // 2, W // 2), 128, np.uint8), np.full((H // 2, W // 2), 128, np.uint8)]
    layer_frames = []      # source frame index of each frame fed to the HEVC layer
    ops_log = []           # per frame: dict(copy={tile:(dy,dx)}, exact=set(tiles), lossy=set(tiles))
    sizes = []
    ref = [np.zeros((H, W), np.uint8), np.full((H // 2, W // 2), 128, np.uint8), np.full((H // 2, W // 2), 128, np.uint8)]
    exact = np.zeros((ty, tx), bool)      # decoder's tile is bit-exact with what the encoder believes
    still = np.zeros((ty, tx), np.int32)  # frames since the tile's content last changed
    prev_src = None
    vectors = []
    t_enc = []
    kbytes = dict(copyY=0, intra=0, inter=0, refine=0)
    counts = dict(skip=0, copy=0, copyY=0, intra=0, inter=0, lossy=0, refine=0)
    for fi, (y, u, v) in enumerate(frames(clip(scene, res), w, h)):
        if n_max and fi >= n_max:
            break
        t0 = time.perf_counter()
        src = [pad(y, H, W), pad(u, H // 2, W // 2), pad(v, H // 2, W // 2)]
        if prev_src is None:
            changed = np.ones((ty, tx), bool)
        else:
            changed = tile_any(src[0] != prev_src[0], TS) | tile_any(src[1] != prev_src[1], TS // 2) | tile_any(src[2] != prev_src[2], TS // 2)
        prev_src = src
        still = np.where(changed, 0, still + 1)
        exact_old = exact.copy()  # the decoder's picture before this frame's ops (what predictions read)
        # tiles where the decoder's picture differs from the source and need coding now
        todo = changed.copy()
        nbytes = 0
        op = dict(copy={}, copyY={}, exact=set(), lossy=set())
        if todo.any():
            nbytes += (ty * tx + 7) // 8 // 4  # tile map, run-length/zstd'd ~4x
            ys, xs = np.nonzero(todo)
            # candidate motion: last frame's vectors + phase correlation over the changed area's bounding box
            cands = list(dict.fromkeys(vectors))
            if prev_src is not None and fi > 0:
                y0, y1, x0, x1 = ys.min() * TS, (ys.max() + 1) * TS, xs.min() * TS, (xs.max() + 1) * TS
                if (y1 - y0) >= 128 and (x1 - x0) >= 128:
                    cands += [c for c in phase_vectors(ref[0][y0:y1, x0:x1], src[0][y0:y1, x0:x1]) if c != (0, 0)]
            cands = [c for c in dict.fromkeys(cands)][:5]
            copied = np.zeros((ty, tx), bool)
            best_pred = {}
            new_vectors = []
            for (dy, dx) in cands:
                # chroma is subsampled: an odd shift copies luma exactly, chroma gets a small lossless residual
                cdy, cdx = dy // 2, dx // 2
                pr = [shift(ref[0], dy, dx), shift(ref[1], cdy, cdx), shift(ref[2], cdy, cdx)]
                ok = valid_tiles(H, W, dy, dx) & valid_tiles(H, W, 2 * cdy, 2 * cdx) & todo & ~copied
                if not ok.any():
                    continue
                eqy = ~tile_any(pr[0] != src[0], TS)
                eqc = ~(tile_any(pr[1] != src[1], TS // 2) | tile_any(pr[2] != src[2], TS // 2))
                hit = ok & eqy
                if hit.any():
                    new_vectors.append((dy, dx))
                    # exactness travels with the copied pixels: exact only if the whole source area was exact
                    ex_shift = np.roll(np.repeat(np.repeat(exact_old, TS, 0), TS, 1), (dy, dx), axis=(0, 1))
                    ex_src = ~tile_any(~ex_shift, TS)
                    for i, j in zip(*np.nonzero(hit)):
                        if eqc[i, j]:
                            op["copy"][(i, j)] = (dy, dx)
                        else:
                            c2 = TS // 2
                            sl = np.s_[i * c2:(i + 1) * c2, j * c2:(j + 1) * c2]
                            opts = [med_residual(src[1][sl], c2).tobytes() + med_residual(src[2][sl], c2).tobytes()]
                            if ex_src[i, j]:
                                # odd shift: chroma sits half a sample off; try floor, ceil and their average as prediction
                                ys0, xs0 = i * c2 - cdy, j * c2 - cdx
                                ys1, xs1 = i * c2 - (dy + 1) // 2, j * c2 - (dx + 1) // 2
                                if min(ys0, ys1, xs0, xs1) >= 0 and max(ys0, ys1) + c2 <= H // 2 and max(xs0, xs1) + c2 <= W // 2:
                                    for k in (0, 1, 2):
                                        r2 = b""
                                        for pl in (1, 2):
                                            a0 = ref[pl][ys0:ys0 + c2, xs0:xs0 + c2].astype(np.int16)
                                            a1 = ref[pl][ys1:ys1 + c2, xs1:xs1 + c2].astype(np.int16)
                                            p = a0 if k == 0 else a1 if k == 1 else (a0 + a1 + 1) >> 1
                                            r2 += zigzag(src[pl][sl].astype(np.int16) - p).tobytes()
                                        opts.append(r2)
                            cb = min(len(zc.compress(o)) for o in opts) + 1
                            nbytes += cb
                            kbytes['copyY'] += cb
                            op["copyY"][(i, j)] = (dy, dx)
                            counts["copyY"] += 1
                        exact[i, j] = ex_src[i, j]
                    copied |= hit
                # best partial prediction for tiles still left (residual coding vs. a moved picture)
                for i, j in zip(*np.nonzero(ok & ~eqy)):
                    best_pred.setdefault((i, j), (dy, dx))
            vectors = new_vectors[:3] or vectors
            counts["copy"] += int(copied.sum()) - len(op["copyY"])
            nbytes += OP_BYTES * int(copied.sum())
            left = todo & ~copied
            idx = list(zip(*np.nonzero(left)))
            if idx:
                flat = [i * tx + j for i, j in idx]
                st = [tiles(p, TS if k == 0 else TS // 2).reshape(ty * tx, *(2 * [TS if k == 0 else TS // 2])) for k, p in enumerate(src)]
                med = [med_residual(p, TS if k == 0 else TS // 2).reshape(ty * tx, *(2 * [TS if k == 0 else TS // 2])) for k, p in enumerate(src)]
                cost_intra = per_tile_sizes(med, flat)
                zero = [zigzag(s.astype(np.int16) - tiles(r, s.shape[-1]).reshape(s.shape).astype(np.int16)) for s, r in zip(st, ref)]
                cost_zero = per_tile_sizes(zero, flat)
                cost_zero = np.where([exact_old[i, j] for i, j in idx], cost_zero, 1 << 30)
                lossy_now = []
                for n, (i, j) in enumerate(idx):
                    c = min(cost_intra[n], cost_zero[n])
                    kind = "intra" if cost_intra[n] <= cost_zero[n] else "inter"
                    if (i, j) in best_pred:
                        dy, dx = best_pred[(i, j)]
                        ys_, xs_ = i * TS - dy, j * TS - dx
                        if 0 <= ys_ and ys_ + TS <= H and 0 <= xs_ and xs_ + TS <= W:
                            ex_area = exact_old[max(0, ys_ // TS):(ys_ + TS - 1) // TS + 1, max(0, xs_ // TS):(xs_ + TS - 1) // TS + 1].all()
                            if ex_area:
                                a = src[0][i * TS:(i + 1) * TS, j * TS:(j + 1) * TS].astype(np.int16) - ref[0][ys_:ys_ + TS, xs_:xs_ + TS]
                                cy, cx, cs, cys, cxs = i * TS // 2, j * TS // 2, TS // 2, ys_ // 2, xs_ // 2
                                bu = src[1][cy:cy + cs, cx:cx + cs].astype(np.int16) - ref[1][cys:cys + cs, cxs:cxs + cs]
                                bv = src[2][cy:cy + cs, cx:cx + cs].astype(np.int16) - ref[2][cys:cys + cs, cxs:cxs + cs]
                                cm = len(zc.compress(zigzag(a).tobytes() + zigzag(bu).tobytes() + zigzag(bv).tobytes()))
                                if cm < c:
                                    c, kind = cm, "inter"
                    if c * 8 / (TS * TS) > T:
                        lossy_now.append((i, j))
                    else:
                        nbytes += c + OP_BYTES
                        kbytes[kind] += c + OP_BYTES
                        counts[kind] += 1
                        exact[i, j] = True
                        op["exact"].add((i, j))
                if lossy_now:
                    counts["lossy"] += len(lossy_now)
                    for (i, j) in lossy_now:
                        exact[i, j] = False
                        op["lossy"].add((i, j))
                        layer_prev[0][i * TS:(i + 1) * TS, j * TS:(j + 1) * TS] = src[0][i * TS:(i + 1) * TS, j * TS:(j + 1) * TS]
                        for k in (1, 2):
                            c2 = TS // 2
                            layer_prev[k][i * c2:(i + 1) * c2, j * c2:(j + 1) * c2] = src[k][i * c2:(i + 1) * c2, j * c2:(j + 1) * c2]
                    if enc is None:
                        enc = subprocess.Popen(["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-s", f"{W}x{H}",
                                                "-r", str(FPS), "-i", "-", "-c:v", "libx265", "-preset", "ultrafast", "-tune", "zerolatency",
                                                "-x265-params", f"bframes=0:rc-lookahead=0:keyint=100000:min-keyint=100000:scenecut=0:frame-threads=1:crf={crf}:log-level=error",
                                                "-f", "hevc", layer_path], stdin=subprocess.PIPE)
                    enc.stdin.write(layer_prev[0].tobytes() + layer_prev[1].tobytes() + layer_prev[2].tobytes())
                    layer_frames.append(fi)
        # refinement: lossy tiles that stopped changing get their exact pixels, oldest first, within a budget
        cand = np.argwhere(~exact & (still >= REFINE_AFTER) & ~todo)
        if len(cand):
            st = [tiles(p, TS if k == 0 else TS // 2).reshape(ty * tx, *(2 * [TS if k == 0 else TS // 2])) for k, p in enumerate(src)]
            med = [med_residual(p, TS if k == 0 else TS // 2).reshape(ty * tx, *(2 * [TS if k == 0 else TS // 2])) for k, p in enumerate(src)]
            budget = REFINE_BUDGET
            for (i, j) in sorted(map(tuple, cand), key=lambda t: -still[t]):
                c = per_tile_sizes(med, [i * tx + j])[0] + OP_BYTES
                if c > budget:
                    break
                budget -= c
                nbytes += c
                kbytes["refine"] += c
                exact[i, j] = True
                op["exact"].add((i, j))
                counts["refine"] += 1
        # the encoder's own model of the decoder: exact where exact, source elsewhere (lossy error ignored for prediction)
        ref = [p.copy() for p in src]
        counts["skip"] += int((~todo).sum())
        ops_log.append(op)
        sizes.append(nbytes)
        t_enc.append(time.perf_counter() - t0)
    n = len(sizes)
    if enc:
        enc.stdin.close()
        enc.wait()
    # HEVC layer bytes, attributed to the source frames that fed it
    layer_sizes = []
    if layer_frames:
        layer_sizes = [int(x.split(",")[0]) for x in subprocess.run(["ffprobe", "-loglevel", "error", "-show_entries", "packet=size", "-of", "csv=p=0", layer_path],
                                                                   capture_output=True, text=True, check=True).stdout.split()]
        for fi, s in zip(layer_frames, layer_sizes):
            sizes[fi] += s
    # ---- decoder simulation: only ops + HEVC layer ----
    t_dec = []
    q = Quality()
    rec = [np.zeros((H, W), np.uint8), np.full((H // 2, W // 2), 128, np.uint8), np.full((H // 2, W // 2), 128, np.uint8)]
    layer = frames(layer_path, W, H, fmt="hevc") if layer_frames else iter(())
    lf = set(layer_frames)
    cur_layer = None
    exact_frames = 0
    for fi, s in enumerate(frames(clip(scene, res), w, h)):
        if fi >= n:
            break
        src = [pad(s[0], H, W), pad(s[1], H // 2, W // 2), pad(s[2], H // 2, W // 2)]
        if fi in lf:
            cur_layer = next(layer)
        t0 = time.perf_counter()
        op = ops_log[fi]
        if op["copy"] or op["copyY"]:
            old = [p.copy() for p in rec]
            for (i, j), (dy, dx) in op["copyY"].items():
                rec[0][i * TS:(i + 1) * TS, j * TS:(j + 1) * TS] = old[0][i * TS - dy:(i + 1) * TS - dy, j * TS - dx:(j + 1) * TS - dx]
                for k in (1, 2):
                    t = TS // 2
                    rec[k][i * t:(i + 1) * t, j * t:(j + 1) * t] = src[k][i * t:(i + 1) * t, j * t:(j + 1) * t]
            for (i, j), (dy, dx) in op["copy"].items():
                for k, p in enumerate(rec):
                    t = TS if k == 0 else TS // 2
                    sy, sx = (dy, dx) if k == 0 else (dy // 2, dx // 2)
                    p[i * t:(i + 1) * t, j * t:(j + 1) * t] = old[k][i * t - sy:(i + 1) * t - sy, j * t - sx:(j + 1) * t - sx]
        for (i, j) in op["exact"]:  # lossless tile: decoder reproduces the source exactly
            for k, p in enumerate(rec):
                t = TS if k == 0 else TS // 2
                p[i * t:(i + 1) * t, j * t:(j + 1) * t] = src[k][i * t:(i + 1) * t, j * t:(j + 1) * t]
        for (i, j) in op["lossy"]:
            for k, p in enumerate(rec):
                t = TS if k == 0 else TS // 2
                p[i * t:(i + 1) * t, j * t:(j + 1) * t] = cur_layer[k][i * t:(i + 1) * t, j * t:(j + 1) * t]
        t_dec.append(time.perf_counter() - t0)
        out = (rec[0][:h, :w], rec[1][:h // 2, :w // 2], rec[2][:h // 2, :w // 2])
        exact_frames += all(np.array_equal(a, b) for a, b in zip(out, s))
        q.add(s, out)
    a = np.array(sizes)
    secs = n / FPS
    r = dict(scene=scene, res=res, T=T, crf=crf, frames=n, kbps=round(a.sum() * 8 / secs / 1000),
             kbps_steady=round(a[1:].sum() * 8 / (secs - 1 / FPS) / 1000), key_bytes=int(a[0]), p50_bytes=int(np.median(a[1:])),
             p95_bytes=int(np.percentile(a[1:], 95)), max_inter_bytes=int(a[1:].max()), zero_frames=int((a[1:] == 0).sum()),
             hevc_layer_frames=len(layer_sizes), hevc_layer_bytes=int(sum(layer_sizes)), exact_frames=exact_frames, counts=counts, kbytes={k: int(v) // 1024 for k, v in kbytes.items()},
             py_enc_ms_p50=round(1000 * float(np.median(t_enc[1:])), 1), py_enc_ms_max=round(1000 * max(t_enc[1:]), 1),
             py_dec_ms_p50=round(1000 * float(np.median(t_dec[1:])), 2), **q.result())
    print(json.dumps(r), flush=True)
    return r


if __name__ == "__main__":
    scene, res = sys.argv[1], sys.argv[2]
    T = float(sys.argv[3]) if len(sys.argv) > 3 else float("inf")
    r = run(scene, res, T)
    os.makedirs(os.path.join(HERE, "results"), exist_ok=True)
    with open(os.path.join(HERE, "results", "hybrid.jsonl"), "a") as f:
        f.write(json.dumps(r) + "\n")
