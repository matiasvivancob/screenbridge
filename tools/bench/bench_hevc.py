#!/usr/bin/env python3
"""HEVC/H.264 baseline on the synthetic clips (x265/x264 as a stand-in for VideoToolbox / VA-API).

Each job encodes one clip with low-delay settings (no B-frames, no lookahead, one frame thread, a single IDR at the
start, keyframes otherwise on demand only), decodes it back and measures, against the yuv420p source:
bytes/s, per-frame sizes, encode speed of this CPU, PSNR-Y, PSNR on text/edge pixels, SSIM-Y.
Downscaled jobs are upscaled back (bicubic) before measuring; fps-capped jobs are measured as shown: each source frame
against the newest decoded frame at that time.
Usage: bench_hevc.py [group ...]  (groups: base sweep scale fps; default all). Writes results/hevc_<group>.json.
"""
import json, os, subprocess, sys, time
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from common import DATA, FPS, RES, Quality, clip, frames

ENC = os.path.join(DATA, "enc")
HERE = os.path.dirname(os.path.abspath(__file__))
SCENES = ["idle", "typing", "scroll", "drag", "video"]


def x265_params(mode):
    p = "bframes=0:rc-lookahead=0:keyint=100000:min-keyint=100000:scenecut=0:frame-threads=1:log-level=error"
    if mode[0] == "abr":
        kbps, buf = mode[1] * 1000, mode[2]
        p += f":bitrate={kbps}:vbv-maxrate={kbps}:vbv-bufsize={int(kbps * buf)}"
    elif mode[0] == "qp":
        p += f":qp={mode[1]}"
    else:
        p += f":crf={mode[1]}"
    return p


def run(job):
    w, h = RES[job["res"]]
    src = clip(job["scene"], job["res"])
    out = os.path.join(ENC, job["name"] + (".hevc" if job["codec"] == "x265" else ".h264"))
    vf, div, sc = [], job.get("fps_div", 1), job.get("scale", 1.0)
    if div > 1:
        vf.append(f"select='not(mod(n\\,{div}))',setpts=N/({FPS // div}*TB)")
    if sc != 1.0:
        vf.append(f"scale={int(w * sc) // 2 * 2}:{int(h * sc) // 2 * 2}:flags=bicubic")
    cmd = ["ffmpeg", "-loglevel", "error", "-y", "-i", src]
    if vf:
        cmd += ["-vf", ",".join(vf)]
    cmd += ["-r", str(FPS // div)]
    mode = job["mode"]
    if job["codec"] == "x265":
        cmd += ["-c:v", "libx265", "-preset", job["preset"], "-tune", "zerolatency", "-x265-params", x265_params(mode)]
    else:
        cmd += ["-c:v", "libx264", "-preset", job["preset"], "-tune", "zerolatency", "-bf", "0", "-g", "100000", "-sc_threshold", "0",
                "-threads", "4"]
        cmd += (["-b:v", f"{mode[1]}M", "-maxrate", f"{mode[1]}M", "-bufsize", f"{mode[1] * mode[2]}M"] if mode[0] == "abr" else ["-crf", str(mode[1])])
    cmd += ["-f", "hevc" if job["codec"] == "x265" else "h264", out]
    t = time.time()
    subprocess.run(cmd, check=True)
    enc_s = time.time() - t
    sizes = [int(x.split(",")[0]) for x in subprocess.run(
        ["ffprobe", "-loglevel", "error", "-show_entries", "packet=size,flags", "-of", "csv=p=0", out],
        capture_output=True, text=True, check=True).stdout.split()]
    n_src = int(job.get("frames", 180))
    secs = n_src / FPS
    q = Quality()
    up = f"scale={w}:{h}:flags=bicubic" if sc != 1.0 else None
    dec = frames(out, w, h, vf=up)
    shown = None
    for i, s in enumerate(frames(src, w, h)):
        if i % div == 0:
            shown = next(dec, shown)
        q.add(s, shown)
    a = np.array(sizes)
    r = dict(job, bytes_total=int(a.sum()), kbps=round(a.sum() * 8 / secs / 1000), kbps_steady=round(a[1:].sum() * 8 / (secs - 1 / FPS) / 1000),
             key_bytes=int(a[0]), p50_bytes=int(np.median(a[1:])), p95_bytes=int(np.percentile(a[1:], 95)), max_inter_bytes=int(a[1:].max()),
             frames_coded=len(a), enc_fps_here=round(len(a) / enc_s, 1), **q.result())
    print(json.dumps(r), flush=True)
    return r


def jobs(group):
    J = []
    if group == "base":
        for res in ["1440", "1080"]:
            for sc in SCENES:
                J += [dict(name=f"{sc}_{res}_x265uf_abr30", scene=sc, res=res, codec="x265", preset="ultrafast", mode=("abr", 30, 1.0)),
                      dict(name=f"{sc}_{res}_x265uf_cbr30tight", scene=sc, res=res, codec="x265", preset="ultrafast", mode=("abr", 30, 1 / 30)),
                      dict(name=f"{sc}_{res}_x265sf_abr30", scene=sc, res=res, codec="x265", preset="superfast", mode=("abr", 30, 1.0)),
                      dict(name=f"{sc}_{res}_x265uf_crf22", scene=sc, res=res, codec="x265", preset="ultrafast", mode=("crf", 22)),
                      dict(name=f"{sc}_{res}_x264uf_abr30", scene=sc, res=res, codec="x264", preset="ultrafast", mode=("abr", 30, 1.0))]
    elif group == "sweep":
        for sc in ["typing", "scroll", "drag", "video"]:
            for mb in [2, 4, 8, 15, 30, 60]:
                J.append(dict(name=f"{sc}_1440_x265uf_abr{mb}", scene=sc, res="1440", codec="x265", preset="ultrafast", mode=("abr", mb, 1.0)))
            for crf in [14, 18, 26, 30]:
                J.append(dict(name=f"{sc}_1440_x265uf_crf{crf}", scene=sc, res="1440", codec="x265", preset="ultrafast", mode=("crf", crf)))
    elif group == "scale":
        for sc in SCENES:
            for f in [0.75, 0.5]:
                J.append(dict(name=f"{sc}_1440_x265uf_crf22_s{f}", scene=sc, res="1440", codec="x265", preset="ultrafast", mode=("crf", 22), scale=f))
    elif group == "fps":
        for sc in SCENES:
            for d in [2, 4]:
                J.append(dict(name=f"{sc}_1440_x265uf_crf22_fps{60 // d}", scene=sc, res="1440", codec="x265", preset="ultrafast", mode=("crf", 22), fps_div=d))
    elif group == "scaleqp":  # constant QP: x265's CRF depends on resolution/fps, QP does not
        for sc in SCENES:
            for f in [1.0, 0.75, 0.5]:
                J.append(dict(name=f"{sc}_1440_x265uf_qp24_s{f}", scene=sc, res="1440", codec="x265", preset="ultrafast", mode=("qp", 24), scale=f))
    elif group == "fpsqp":
        for sc in SCENES:
            for d in [2, 4]:
                J.append(dict(name=f"{sc}_1440_x265uf_qp24_fps{60 // d}", scene=sc, res="1440", codec="x265", preset="ultrafast", mode=("qp", 24), fps_div=d))
    return J


if __name__ == "__main__":
    os.makedirs(ENC, exist_ok=True)
    os.makedirs(os.path.join(HERE, "results"), exist_ok=True)
    for g in sys.argv[1:] or ["base", "sweep", "scale", "fps", "scaleqp", "fpsqp"]:
        with ProcessPoolExecutor(int(os.environ.get("JOBS", "4"))) as ex:
            res = list(ex.map(run, jobs(g)))
        with open(os.path.join(HERE, "results", f"hevc_{g}.json"), "w") as f:
            json.dump(res, f, indent=1)
