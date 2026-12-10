#!/usr/bin/env python3
"""Deterministic desktop-like test clips for the bandwidth benchmark.

Writes lossless FFV1 (yuv420p, what the encoders see) clips to $BENCHDATA (default /home/user/benchdata):
  idle, typing, scroll, drag, video  x  2560x1440 and 1920x1080, 60 fps, 3 s each (180 frames).
Same seed -> same pixels. Usage: synth.py [--seconds 3] [--only typing,scroll] [--res 1440,1080]
"""
import argparse, os, subprocess, sys
import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy import ndimage

DATA = os.environ.get("BENCHDATA", "/home/user/benchdata")
FPS = 60
MONO = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
SANS = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
SANSB = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
WORDS = ("let mut fn self return match Some None Ok Err impl struct pub use frame chunk decode encode packet socket "
         "width height buffer bytes stream viewer sender present queue tile hash scroll window display codec").split()
PROSE = ("the quick brown fox jumps over a lazy dog while screen streaming sends only what changed between frames and "
         "everything else stays exactly where it was on the remote monitor so text remains sharp and readable").split()


def noise_field(rng, h, w, octaves=5, base=8):
    """Smooth fractal value noise in [0,1]."""
    out = np.zeros((h, w), np.float32)
    amp, tot = 1.0, 0.0
    for o in range(octaves):
        gh, gw = base * 2 ** o + 1, int(base * 2 ** o * w / h) + 1
        g = rng.random((gh, gw)).astype(np.float32)
        out += amp * ndimage.zoom(g, (h / gh, w / gw), order=3)[:h, :w]
        tot += amp
        amp *= 0.5
    out /= tot
    return (out - out.min()) / (out.max() - out.min() + 1e-6)


def wallpaper(rng, w, h):
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    u, v = x / w, y / h
    c = np.array([[40, 70, 140], [150, 60, 120], [30, 120, 130], [230, 150, 80]], np.float32)
    img = ((1 - u) * (1 - v))[..., None] * c[0] + (u * (1 - v))[..., None] * c[1] + ((1 - u) * v)[..., None] * c[2] + (u * v)[..., None] * c[3]
    img += (noise_field(rng, h, w, 4, 3)[..., None] - 0.5) * 40
    return np.clip(img, 0, 255).astype(np.uint8)


def code_line(rng, n=None):
    n = n or rng.integers(2, 9)
    ind = "    " * int(rng.integers(0, 4))
    return ind + " ".join(rng.choice(WORDS, n)) + rng.choice([";", " {", "", "(x, y)", " }", ","])


class Fonts:
    def __init__(self, s):
        self.s = s
        self.mono = ImageFont.truetype(MONO, max(10, round(15 * s)))
        self.sans = ImageFont.truetype(SANS, max(10, round(15 * s)))
        self.h1 = ImageFont.truetype(SANSB, max(14, round(26 * s)))
        self.lh = round(20 * s)
        self.cw = self.mono.getlength("M")


SYN = [(220, 220, 220), (86, 156, 214), (197, 134, 192), (206, 145, 120), (78, 201, 176), (220, 220, 170)]


def draw_code(d, f, x, y, lines, first_no=1):
    for i, ln in enumerate(lines):
        yy = y + i * f.lh
        d.text((x, yy), f"{first_no + i:4d}", font=f.mono, fill=(110, 110, 110))
        xx = x + 6 * f.cw
        for j, word in enumerate(ln.split(" ")):
            col = SYN[(sum(map(ord, word)) + j) % len(SYN)] if word else SYN[0]
            d.text((xx, yy), word, font=f.mono, fill=col)
            xx += (len(word) + 1) * f.cw


def window(f, w, h, title, kind, rng):
    """A window image (RGB numpy): 'editor' (dark code) or 'browser' (white page, prose, a photo)."""
    s = f.s
    im = Image.new("RGB", (w, h), (30, 30, 30) if kind == "editor" else (255, 255, 255))
    d = ImageDraw.Draw(im)
    bar = round(28 * s)
    d.rectangle([0, 0, w, bar], fill=(58, 58, 60) if kind == "editor" else (232, 232, 235))
    for k, c in enumerate([(255, 95, 86), (255, 189, 46), (39, 201, 63)]):
        cx = round((16 + 20 * k) * s)
        d.ellipse([cx - 6 * s, bar / 2 - 6 * s, cx + 6 * s, bar / 2 + 6 * s], fill=c)
    d.text((w / 2 - 60 * s, bar / 2 - 9 * s), title, font=f.sans, fill=(200, 200, 200) if kind == "editor" else (60, 60, 60))
    if kind == "editor":
        draw_code(d, f, round(8 * s), bar + round(8 * s), [code_line(rng) for _ in range((h - bar) // f.lh)])
    else:
        y = bar + round(20 * s)
        d.text((round(30 * s), y), "ScreenBridge streaming notes", font=f.h1, fill=(20, 20, 20))
        y += round(50 * s)
        ph = round(180 * s)
        photo = (noise_field(rng, ph, round(320 * s), 5, 3) * 255).astype(np.uint8)
        im.paste(Image.fromarray(np.stack([photo, (photo * 0.8).astype(np.uint8), 255 - photo], -1)), (round(30 * s), y))
        tx = round(370 * s)
        while y < h - f.lh:
            line = " ".join(rng.choice(PROSE, 10))
            d.text((tx if y < bar + round(250 * s) else round(30 * s), y), line, font=f.sans, fill=(40, 40, 40))
            y += f.lh
    return np.asarray(im).copy()


def desktop(rng, w, h, f, with_windows=True):
    s = f.s
    img = wallpaper(rng, w, h)
    pim = Image.fromarray(img)
    d = ImageDraw.Draw(pim)
    mb = round(25 * s)
    d.rectangle([0, 0, w, mb], fill=(236, 236, 236))
    x = round(40 * s)
    for t in ["Finder", "File", "Edit", "View", "Go", "Window", "Help"]:
        d.text((x, round(4 * s)), t, font=f.sans, fill=(20, 20, 20))
        x += f.sans.getlength(t) + 22 * s
    d.text((w - 160 * s, round(4 * s)), "Thu 10 Dec  14:32", font=f.sans, fill=(20, 20, 20))
    dk = round(64 * s)
    d.rounded_rectangle([w / 2 - 400 * s, h - dk - 8 * s, w / 2 + 400 * s, h - 8 * s], radius=round(16 * s), fill=(200, 200, 210))
    for k in range(12):
        cx = w / 2 - 370 * s + k * 64 * s
        d.rounded_rectangle([cx, h - dk, cx + 50 * s, h - dk + 50 * s], radius=round(10 * s), fill=tuple(int(v) for v in rng.integers(40, 230, 3)))
    img = np.asarray(pim).copy()
    if with_windows:
        bw, bh = round(1150 * s), round(900 * s)
        img[round(80 * s):round(80 * s) + bh, round(60 * s):round(60 * s) + bw] = window(f, bw, bh, "Safari", "browser", rng)
    return img


def scene_idle(rng, w, h, f, n):
    base = desktop(rng, w, h, f)
    ew, eh = round(1100 * f.s), round(800 * f.s)
    base[round(120 * f.s):round(120 * f.s) + eh, w - ew - round(60 * f.s):w - round(60 * f.s)] = window(f, ew, eh, "main.rs", "editor", rng)
    for _ in range(n):
        yield base


def scene_typing(rng, w, h, f, n):
    s = f.s
    base = desktop(rng, w, h, f)
    ew, eh = round(1100 * s), round(800 * s)
    ex, ey = w - ew - round(60 * s), round(120 * s)
    ed = window(f, ew, eh, "main.rs", "editor", rng)
    bar = round(28 * s)
    # clear the lower half of the editor: that's where the typing goes
    y0 = bar + round(8 * s) + 20 * f.lh
    ed[y0:] = (30, 30, 30)
    pim = Image.fromarray(ed)
    d = ImageDraw.Draw(pim)
    target = [code_line(rng, 6) for _ in range(10)]
    text_x = round(8 * s) + 6 * f.cw
    line, col, next_t = 0, 0, 10
    for i in range(n):
        if i >= next_t and line < len(target):
            ch = target[line][col] if col < len(target[line]) else "\n"
            if ch == "\n":
                line, col = line + 1, 0
                if line < len(target):
                    d.text((round(8 * s), y0 + line * f.lh), f"{21 + line:4d}", font=f.mono, fill=(110, 110, 110))
            else:
                d.text((text_x + col * f.cw, y0 + line * f.lh), ch, font=f.mono, fill=SYN[(line + col // 5) % len(SYN)])
                col += 1
            next_t = i + int(rng.integers(5, 10))  # ~8 chars/s
        frame = np.asarray(pim).copy()
        if (i // 30) % 2 == 0:  # caret blinks every 500 ms
            cx = int(text_x + col * f.cw)
            frame[y0 + line * f.lh:y0 + (line + 1) * f.lh - 2, cx:cx + max(1, round(2 * s))] = 230
        out = base.copy()
        out[ey:ey + eh, ex:ex + ew] = frame
        yield out


def scene_scroll(rng, w, h, f, n, speed=12):
    """Maximized editor scrolled continuously at `speed`*scale px/frame (~720 px/s at 1440p)."""
    s = f.s
    mb = round(25 * s)
    page_h = h + int(n * speed * s) + h
    im = Image.new("RGB", (w, page_h), (30, 30, 30))
    draw_code(ImageDraw.Draw(im), f, round(8 * s), 0, [code_line(rng) for _ in range(page_h // f.lh)])
    page = np.asarray(im)
    top = desktop(rng, w, h, f, with_windows=False)[:mb]
    for i in range(n):
        out = np.empty((h, w, 3), np.uint8)
        out[:mb] = top
        off = int(i * speed * s)
        out[mb:] = page[off:off + h - mb]
        yield out


def scene_drag(rng, w, h, f, n):
    s = f.s
    base = desktop(rng, w, h, f, with_windows=False)
    ww, wh = round(1000 * s), round(700 * s)
    win = window(f, ww, wh, "Notes", "browser", rng)
    for i in range(n):
        t = i / max(1, n - 1)
        x = int(100 * s + t * (w - ww - 300 * s))
        y = int(300 * s + 180 * s * np.sin(t * np.pi * 1.5))
        out = base.copy()
        out[y:y + wh, x:x + ww] = win
        yield out


def scene_video(rng, w, h, f, n):
    """Game-like: camera panning/zooming over a detailed terrain, a parallax layer, sprites and sensor grain."""
    big_h, big_w = h * 2, w * 2
    t = noise_field(rng, big_h // 2, big_w // 2, 7, 4)
    t = ndimage.zoom(t, 2, order=1)
    detail = noise_field(rng, big_h // 2, big_w // 2, 3, 64)
    detail = ndimage.zoom(detail, 2, order=1)
    hgt = np.clip(t * 0.85 + detail * 0.15, 0, 1)
    pal = np.array([[20, 40, 120], [40, 90, 180], [220, 210, 150], [60, 140, 50], [30, 90, 30], [110, 100, 90], [250, 250, 250]], np.float32)
    idx = hgt * (len(pal) - 1)
    lo = np.floor(idx).astype(int).clip(0, len(pal) - 2)
    fr = (idx - lo)[..., None]
    terrain = (pal[lo] * (1 - fr) + pal[lo + 1] * fr)
    shade = np.gradient(hgt, axis=1)[..., None] * 900
    terrain = np.clip(terrain + shade, 0, 255).astype(np.uint8)
    clouds = noise_field(rng, h, w * 2, 5, 3)
    yy, xx = np.mgrid[0:h, 0:w]
    sprites = rng.random((12, 4))
    for i in range(n):
        tt = i / FPS
        zoom = 1.0 + 0.25 * np.sin(tt * 1.3)
        cx = big_w / 2 + 600 * np.sin(tt * 0.7) + 300 * tt
        cy = big_h / 2 + 300 * np.cos(tt * 0.9)
        sx = ((xx - w / 2) / zoom + cx).astype(int).clip(0, big_w - 1)
        sy = ((yy - h / 2) / zoom + cy).astype(int).clip(0, big_h - 1)
        frame = terrain[sy, sx].astype(np.float32)
        cl = np.roll(clouds, -int(tt * 900), axis=1)[:, :w][..., None]
        frame = frame * (1 - 0.5 * cl) + 255 * 0.5 * cl
        for k, (a, b, c, d) in enumerate(sprites):
            px = int((a * w + tt * (200 + 400 * c)) % w)
            py = int((b * h + 150 * np.sin(tt * (1 + d) * 3)) % h)
            r = int(20 + 40 * d)
            y0, y1, x0, x1 = max(0, py - r), min(h, py + r), max(0, px - r), min(w, px + r)
            frame[y0:y1, x0:x1] = (255 * c, 80, 255 * d)
        frame += rng.normal(0, 3, frame.shape[:2])[..., None]
        yield np.clip(frame, 0, 255).astype(np.uint8)


SCENES = {"idle": scene_idle, "typing": scene_typing, "scroll": scene_scroll, "drag": scene_drag, "video": scene_video}
RES = {"1440": (2560, 1440), "1080": (1920, 1080)}


def path(scene, res):
    return os.path.join(DATA, f"{scene}_{res}.mkv")


def write(scene, res, seconds):
    w, h = RES[res]
    rng = np.random.default_rng(1234)
    f = Fonts(h / 1440)
    out = path(scene, res)
    p = subprocess.Popen(["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{w}x{h}", "-r", str(FPS),
                          "-i", "-", "-vf", "scale=out_color_matrix=bt709:out_range=tv", "-pix_fmt", "yuv420p",
                          "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709",
                          "-c:v", "ffv1", "-level", "3", "-threads", "4", out], stdin=subprocess.PIPE)
    for fr in SCENES[scene](rng, w, h, f, int(seconds * FPS)):
        p.stdin.write(np.ascontiguousarray(fr).tobytes())
    p.stdin.close()
    if p.wait():
        sys.exit(f"ffmpeg failed for {out}")
    print("wrote", out, flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=float, default=3)
    ap.add_argument("--only", default=",".join(SCENES))
    ap.add_argument("--res", default="1440,1080")
    a = ap.parse_args()
    os.makedirs(DATA, exist_ok=True)
    for r in a.res.split(","):
        for sc in a.only.split(","):
            write(sc, r, a.seconds)
