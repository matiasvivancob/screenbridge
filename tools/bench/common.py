"""Shared helpers: read clips as Y/U/V numpy planes, quality metrics."""
import os, subprocess
import numpy as np
from scipy import ndimage

DATA = os.environ.get("BENCHDATA", "/home/user/benchdata")
RES = {"1440": (2560, 1440), "1080": (1920, 1080)}
FPS = 60


def clip(scene, res):
    return os.path.join(DATA, f"{scene}_{res}.mkv")


def frames(path, w, h, vf=None, fmt=None):
    """Yields (Y, U, V) uint8 planes of a clip/stream decoded by ffmpeg, scaled to w x h if vf says so."""
    cmd = ["ffmpeg", "-loglevel", "error"] + (["-f", fmt] if fmt else []) + ["-i", path]
    if vf:
        cmd += ["-vf", vf]
    cmd += ["-f", "rawvideo", "-pix_fmt", "yuv420p", "-"]
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, bufsize=1 << 24)
    ys, cs = w * h, (w // 2) * (h // 2)
    while True:
        b = p.stdout.read(ys + 2 * cs)
        if len(b) < ys + 2 * cs:
            break
        a = np.frombuffer(b, np.uint8)
        yield a[:ys].reshape(h, w), a[ys:ys + cs].reshape(h // 2, w // 2), a[ys + cs:].reshape(h // 2, w // 2)
    p.stdout.close()
    p.wait()


def text_mask(y):
    """Pixels on or next to a sharp luma edge (text, UI lines): where text blur shows first."""
    yi = y.astype(np.int16)
    gx = np.abs(np.diff(yi, axis=1, append=yi[:, -1:]))
    gy = np.abs(np.diff(yi, axis=0, append=yi[-1:, :]))
    m = (gx > 40) | (gy > 40)
    return ndimage.binary_dilation(m, iterations=1)


def mse(a, b, mask=None):
    d = a.astype(np.float32) - b.astype(np.float32)
    d *= d
    if mask is not None:
        n = mask.sum()
        return float(d[mask].sum() / n) if n else 0.0
    return float(d.mean())


def psnr(m):
    return 99.0 if m <= 1e-10 else 10 * np.log10(255 * 255 / m)


def ssim(a, b):
    """SSIM on luma, 8x8 uniform windows (like ffmpeg's ssim filter, not the Gaussian original)."""
    a, b = a.astype(np.float32), b.astype(np.float32)
    f = lambda x: ndimage.uniform_filter(x, 8)
    ma, mb = f(a), f(b)
    va, vb, cov = f(a * a) - ma * ma, f(b * b) - mb * mb, f(a * b) - ma * mb
    c1, c2 = (0.01 * 255) ** 2, (0.03 * 255) ** 2
    s = ((2 * ma * mb + c1) * (2 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2))
    return float(s.mean())


class Quality:
    """Accumulates per-frame quality of shown pictures vs the source."""

    def __init__(self, ssim_every=6):
        self.n = 0
        self.mse_y = []
        self.mse_t = []
        self.ssim = []
        self.every = ssim_every

    def add(self, src, out):
        sy, oy = src[0], out[0]
        m = text_mask(sy)
        self.mse_y.append(mse(sy, oy))
        self.mse_t.append(mse(sy, oy, m))
        if self.n % self.every == 0:
            self.ssim.append(ssim(sy, oy))
        self.n += 1

    def result(self):
        return {
            "psnr_y": round(psnr(np.mean(self.mse_y)), 2),
            "psnr_text": round(psnr(np.mean(self.mse_t)), 2),
            "psnr_text_worst": round(min(psnr(x) for x in self.mse_t), 2),
            "ssim_y": round(float(np.mean(self.ssim)), 5),
        }
