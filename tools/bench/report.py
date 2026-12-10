#!/usr/bin/env python3
"""Turns results/*.json into the markdown tables of RESULTS.md (printed to stdout)."""
import glob, hashlib, json, os, subprocess
import numpy as np
from common import DATA, RES, clip, frames

HERE = os.path.dirname(os.path.abspath(__file__))
R = os.path.join(HERE, "results")
SC = ["idle", "typing", "scroll", "drag", "video"]
WIRE = (1200 + 9 + 8 + 20 + 38) / 1200  # app header + UDP + IPv4 + Ethernet (header, FCS, preamble, gap) per 1200-byte chunk


def load(name):
    with open(os.path.join(R, name)) as f:
        return {r["name"]: r for r in json.load(f)}


def kb(b):
    return f"{b / 1024:.1f}"


def mbps(k):
    return f"{k / 1000:.2f}"


def ms(b, link_mbps):
    return f"{b * WIRE * 8 / (link_mbps * 1e3):.2f}"


def table(head, rows):
    print("| " + " | ".join(head) + " |")
    print("|" + "---|" * len(head))
    for r in rows:
        print("| " + " | ".join(str(x) for x in r) + " |")
    print()


def base():
    b = load("hevc_base.json")
    for res in ["1440", "1080"]:
        print(f"#### {RES[res][0]}x{RES[res][1]}, 60 fps, 3 s clips\n")
        rows = []
        for sc in SC:
            for cfg, label in [("x265uf_abr30", "x265 ultrafast ABR 30 (VT proxy)"), ("x265uf_cbr30tight", "x265 ultrafast CBR 30, 2-frame VBV"),
                               ("x265sf_abr30", "x265 superfast ABR 30"), ("x265uf_crf22", "x265 ultrafast CRF 22"), ("x264uf_abr30", "x264 ultrafast ABR 30")]:
                r = b[f"{sc}_{res}_{cfg}"]
                rows.append([sc, label, mbps(r["kbps_steady"]), kb(r["key_bytes"]), kb(r["p50_bytes"]), kb(r["p95_bytes"]), kb(r["max_inter_bytes"]),
                             r["psnr_y"], r["psnr_text"], r["psnr_text_worst"], f"{r['ssim_y']:.4f}"])
        table(["clip", "encoder", "Mbps (after 1st frame)", "keyframe KB", "p50 KB", "p95 KB", "max P-frame KB", "PSNR-Y", "text PSNR", "worst-frame text PSNR", "SSIM-Y"], rows)


def sweep():
    s = load("hevc_sweep.json")
    b = load("hevc_base.json")
    rows = []
    for sc in ["typing", "scroll", "drag", "video"]:
        for mb in [2, 4, 8, 15, 30, 60]:
            r = s[f"{sc}_1440_x265uf_abr{mb}"]
            rows.append([sc, f"ABR {mb}", mbps(r["kbps_steady"]), kb(r["key_bytes"]), kb(r["max_inter_bytes"]), r["psnr_text"], r["psnr_text_worst"], f"{r['ssim_y']:.4f}"])
        for crf in [14, 18, 22, 26, 30]:
            r = s.get(f"{sc}_1440_x265uf_crf{crf}") or b[f"{sc}_1440_x265uf_crf{crf}"]
            rows.append([sc, f"CRF {crf}", mbps(r["kbps_steady"]), kb(r["key_bytes"]), kb(r["max_inter_bytes"]), r["psnr_text"], r["psnr_text_worst"], f"{r['ssim_y']:.4f}"])
    table(["clip (1440p)", "x265 ultrafast", "Mbps used", "keyframe KB", "max P-frame KB", "text PSNR", "worst-frame text PSNR", "SSIM-Y"], rows)


def scale_fps():
    s = load("hevc_scaleqp.json")
    f = load("hevc_fpsqp.json")
    rows = []
    for sc in SC:
        r1 = s[f"{sc}_1440_x265uf_qp24_s1.0"]
        for k in [1.0, 0.75, 0.5]:
            r = s[f"{sc}_1440_x265uf_qp24_s{k}"]
            rows.append([sc, k, mbps(r["kbps_steady"]), kb(r["key_bytes"]), f"{100 * r['bytes_total'] / r1['bytes_total']:.0f}%", r["psnr_y"], r["psnr_text"], f"{r['ssim_y']:.4f}"])
    print("Downscale, encode (x265 ultrafast, constant QP 24), decode, bicubic upscale back to 2560x1440, compare with the source:\n")
    table(["clip", "scale", "Mbps (after 1st frame)", "keyframe KB", "total bytes vs native", "PSNR-Y", "text PSNR", "SSIM-Y"], rows)
    rows = []
    for sc in SC:
        r1 = s[f"{sc}_1440_x265uf_qp24_s1.0"]
        rows.append([sc, 60, mbps(r1["kbps_steady"]), "100%", r1["psnr_y"], r1["psnr_text"]])
        for d in [2, 4]:
            r = f[f"{sc}_1440_x265uf_qp24_fps{60 // d}"]
            rows.append([sc, 60 // d, mbps(r["kbps_steady"]), f"{100 * r['kbps_steady'] / max(1, r1['kbps_steady']):.0f}%", r["psnr_y"], r["psnr_text"]])
    print("Frame-rate cap (x265 ultrafast, constant QP 24, 1440p). Quality is measured as shown: every 60 Hz source frame against the newest "
          "decoded frame, so a lower rate also scores the staleness (judder) of held frames, not blur:\n")
    table(["clip", "fps", "Mbps (after 1st frame)", "vs 60 fps", "PSNR-Y as shown", "text PSNR as shown"], rows)


def sizes(path):
    return [int(x.split(",")[0]) for x in subprocess.run(["ffprobe", "-loglevel", "error", "-show_entries", "packet=size", "-of", "csv=p=0", path],
                                                         capture_output=True, text=True, check=True).stdout.split()]


def idle():
    rows = []
    for sc in SC:
        w, h = RES["1440"]
        dup, last, n = [], None, 0
        for f in frames(clip(sc, "1440"), w, h):
            d = hashlib.blake2b(f[0].tobytes() + f[1].tobytes() + f[2].tobytes(), digest_size=16).digest()
            dup.append(d == last)
            last = d
            n += 1
        dup = np.array(dup)
        row = [sc, f"{dup.sum()}/{n}"]
        for cfg in ["x265uf_abr30", "x265uf_crf22"]:
            sz = np.array(sizes(os.path.join(DATA, "enc", f"{sc}_1440_{cfg}.hevc")))
            row += [kb(sz[dup].sum()), f"{100 * sz[dup].sum() / sz.sum():.0f}%"]
        rows.append(row)
    print("Frames identical to the previous one, and what x265 spent on them anyway (a capture that only delivers changed frames, "
          "as ScreenCaptureKit and PipeWire do, sends 0 bytes for them):\n")
    table(["clip (1440p)", "unchanged frames", "ABR 30: KB on unchanged", "share of ABR 30 bytes", "CRF 22: KB on unchanged", "share of CRF 22 bytes"], rows)


def hybrid():
    rs = {}
    p = os.path.join(R, "hybrid.jsonl")
    for line in open(p):
        r = json.loads(line)
        if r["frames"] == 180:
            rs[(r["scene"], r["res"], str(r["T"]))] = r
    b = load("hevc_base.json")
    rows = []
    for res in ["1440", "1080"]:
        for sc in SC:
            for cfg, label in [("x265uf_abr30", "HEVC ABR 30 (proxy)"), ("x265uf_crf22", "HEVC CRF 22")]:
                r = b[f"{sc}_{res}_{cfg}"]
                rows.append([f"{sc} {res}", label, mbps(r["kbps_steady"]), kb(r["key_bytes"]), kb(r["p95_bytes"]), kb(r["max_inter_bytes"]), "-", r["psnr_y"], r["psnr_text"], f"{r['ssim_y']:.4f}"])
            for T, label in [("inf", "tile codec, lossless + motion"), ("1.0", "tile codec hybrid (T=1 bpp)")]:
                r = rs.get((sc, res, T))
                if not r:
                    continue
                rows.append([f"{sc} {res}", label, mbps(r["kbps_steady"]), kb(r["key_bytes"]), kb(r["p95_bytes"]), kb(r["max_inter_bytes"]),
                             f"{r['zero_frames']}/{r['frames'] - 1}", r["psnr_y"], r["psnr_text"], f"{r['ssim_y']:.4f}"])
    table(["clip", "codec", "Mbps (after 1st frame)", "1st frame KB", "p95 KB", "max KB", "zero-byte frames", "PSNR-Y", "text PSNR", "SSIM-Y"], rows)
    rows = []
    for k, r in sorted(rs.items()):
        rows.append([f"{k[0]} {k[1]} T={k[2]}", json.dumps(r["counts"]), json.dumps(r.get("kbytes", {})), r["hevc_layer_frames"], kb(r["hevc_layer_bytes"]), r["exact_frames"], r["py_enc_ms_p50"], r["py_dec_ms_p50"]])
    print("Tile decisions over the clip (counts of 64x64 tiles; KB per kind), HEVC layer use, frames bit-exact with the source, Python timing:\n")
    table(["run", "tile counts", "KB by kind", "HEVC layer frames", "HEVC layer KB", "bit-exact frames", "Python enc ms p50", "Python dec ms p50"], rows)


def native():
    n = json.load(open(os.path.join(R, "native_cost.json")))
    rows = [[k, v["skip"], v["copy"], v["coded"], kb(v["bytes"]), v["enc_ms"], v["dec_ms"], v["numpy_phase_corr_ms"], v["lossless_ok"]] for k, v in n.items()]
    table(["1440p frame pair", "skip tiles", "copy tiles", "lossless tiles", "frame KB", "C encode ms (1 thread)", "C decode ms (1 thread)", "motion search ms (numpy FFT)", "decoded bit-exact"], rows)


def serial():
    b = load("hevc_base.json")
    rows = []
    for sc in SC:
        r = b[f"{sc}_1440_x265uf_abr30"]
        for what in ["key_bytes", "p50_bytes", "p95_bytes", "max_inter_bytes"]:
            rows.append([sc, what.replace("_bytes", "").replace("max_inter", "max P"), kb(r[what]), ms(r[what], 100), ms(r[what], 1000)])
    print(f"Wire time of one frame (x265 ABR 30 proxy, 1440p), including {100 * (WIRE - 1):.1f}% UDP/IP/Ethernet overhead per 1200-byte chunk:\n")
    table(["clip", "frame", "KB", "ms at 100 Mbit/s", "ms at 1 Gbit/s"], rows)


if __name__ == "__main__":
    for name, fn in [("base", base), ("sweep", sweep), ("scale_fps", scale_fps), ("idle", idle), ("hybrid", hybrid), ("native", native), ("serial", serial)]:
        print(f"<!-- {name} -->")
        try:
            fn()
        except FileNotFoundError as e:
            print(f"(missing: {e.filename})\n")
