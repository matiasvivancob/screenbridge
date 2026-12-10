// Native (C, one thread) cost of the tile codec's hot loops on a real frame pair, to extrapolate the Python prototype.
// Encoder: per-tile damage compare, motion copy check for the given vectors, LOCO-I/MED residual + zstd(1) per
// remaining tile. Decoder: zstd decompress + MED inverse per coded tile, memcpy per copied tile.
// Build: cc -O2 -o native_cost native_cost.c -lzstd
// Run:   native_cost W H prev.yuv cur.yuv [dy,dx ...]   (yuv420p frames; prints JSON)
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <zstd.h>

#define T 64
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1e3 + t.tv_nsec / 1e6; }

static uint8_t *load(const char *p, size_t n) {
    FILE *f = fopen(p, "rb"); if (!f) { perror(p); exit(1); }
    uint8_t *b = malloc(n); if (fread(b, 1, n, f) != n) { fprintf(stderr, "short %s\n", p); exit(1); }
    fclose(f); return b;
}

static inline int med(int a, int b, int c) {
    int mx = a > b ? a : b, mn = a < b ? a : b;
    return c >= mx ? mn : c <= mn ? mx : a + b - c;
}

// residual of a t x t block at (x,y) of plane p (stride s) into out, tile-local MED (zero outside the tile)
static void med_res(const uint8_t *p, int s, int x, int y, int t, uint8_t *out) {
    for (int j = 0; j < t; j++) {
        const uint8_t *r = p + (size_t)(y + j) * s + x, *u = j ? r - s : NULL;
        for (int i = 0; i < t; i++) {
            int a = i ? r[i - 1] : 0, b = u ? u[i] : 0, c = (i && u) ? u[i - 1] : 0;
            int d = (int8_t)(uint8_t)(r[i] - med(a, b, c));
            *out++ = (uint8_t)((d << 1) ^ (d >> 31));
        }
    }
}

static void med_inv(const uint8_t *res, uint8_t *p, int s, int x, int y, int t) {
    for (int j = 0; j < t; j++) {
        uint8_t *r = p + (size_t)(y + j) * s + x, *u = j ? r - s : NULL;
        for (int i = 0; i < t; i++) {
            int a = i ? r[i - 1] : 0, b = u ? u[i] : 0, c = (i && u) ? u[i - 1] : 0;
            uint8_t z = *res++;
            int d = (z >> 1) ^ -(int)(z & 1);
            r[i] = (uint8_t)(med(a, b, c) + d);
        }
    }
}

static int same(const uint8_t *a, int sa, const uint8_t *b, int sb, int w, int h) {
    for (int j = 0; j < h; j++) if (memcmp(a + (size_t)j * sa, b + (size_t)j * sb, w)) return 0;
    return 1;
}

int main(int argc, char **argv) {
    if (argc < 5) { fprintf(stderr, "usage: W H prev cur [dy,dx...]\n"); return 2; }
    int W = atoi(argv[1]), H = atoi(argv[2]);
    size_t ys = (size_t)W * H, cs = ys / 4, fs = ys + 2 * cs;
    uint8_t *prev = load(argv[3], fs), *cur = load(argv[4], fs);
    int nv = argc - 5, vy[8], vx[8];
    for (int k = 0; k < nv && k < 8; k++) sscanf(argv[5 + k], "%d,%d", &vy[k], &vx[k]);
    int tx = W / T, ty = H / T, nt = tx * ty;  // whole tiles only (the edge strip is ignored: <3% of 1440p)
    uint8_t *state = calloc(nt, 1);            // 0 skip, 1 copy, 2 coded
    int *vec = calloc(nt, sizeof(int));
    uint8_t *blk = malloc(T * T * 3 / 2), *zbuf = malloc(ZSTD_compressBound(T * T * 3 / 2));
    uint8_t **pay = calloc(nt, sizeof(*pay)); size_t *plen = calloc(nt, sizeof(size_t));
    ZSTD_CCtx *cc = ZSTD_createCCtx(); ZSTD_DCtx *dc = ZSTD_createDCtx();
    const uint8_t *pu = prev + ys, *pv = prev + ys + cs, *cu = cur + ys, *cv = cur + ys + cs;
    int reps = 20; double te = 0, td = 0; size_t bytes = 0; int ncopy = 0, ncoded = 0, nskip = 0;
    uint8_t *rec = malloc(fs);
    for (int rep = 0; rep < reps; rep++) {
        bytes = 0; ncopy = ncoded = nskip = 0;
        double t0 = now();
        for (int t = 0; t < nt; t++) {
            int x = (t % tx) * T, y = (t / tx) * T, c = T / 2;
            if (same(cur + (size_t)y * W + x, W, prev + (size_t)y * W + x, W, T, T) &&
                same(cu + (size_t)y / 2 * (W / 2) + x / 2, W / 2, pu + (size_t)y / 2 * (W / 2) + x / 2, W / 2, c, c) &&
                same(cv + (size_t)y / 2 * (W / 2) + x / 2, W / 2, pv + (size_t)y / 2 * (W / 2) + x / 2, W / 2, c, c)) {
                state[t] = 0; nskip++; continue;
            }
            state[t] = 2;
            for (int k = 0; k < nv; k++) {
                int sy = y - vy[k], sx = x - vx[k];
                if (sy < 0 || sx < 0 || sy + T > H || sx + T > W) continue;
                if (same(cur + (size_t)y * W + x, W, prev + (size_t)sy * W + sx, W, T, T)) { state[t] = 1; vec[t] = k; break; }
            }
            if (state[t] == 1) { ncopy++; bytes += 5; continue; }  // (chroma residual for odd shifts not modelled here)
            med_res(cur, W, x, y, T, blk);
            med_res(cu, W / 2, x / 2, y / 2, c, blk + T * T);
            med_res(cv, W / 2, x / 2, y / 2, c, blk + T * T + c * c);
            size_t z = ZSTD_compressCCtx(cc, zbuf, ZSTD_compressBound(T * T * 3 / 2), blk, T * T * 3 / 2, 1);
            free(pay[t]); pay[t] = malloc(z); memcpy(pay[t], zbuf, z); plen[t] = z;
            bytes += z + 5; ncoded++;
        }
        double t1 = now();
        memcpy(rec, prev, fs);
        for (int t = 0; t < nt; t++) {
            int x = (t % tx) * T, y = (t / tx) * T, c = T / 2;
            if (state[t] == 1) {
                int sy = y - vy[vec[t]], sx = x - vx[vec[t]];
                for (int j = 0; j < T; j++) memcpy(rec + (size_t)(y + j) * W + x, prev + (size_t)(sy + j) * W + sx, T);
            } else if (state[t] == 2) {
                ZSTD_decompressDCtx(dc, blk, T * T * 3 / 2, pay[t], plen[t]);
                med_inv(blk, rec, W, x, y, T);
                med_inv(blk + T * T, rec + ys, W / 2, x / 2, y / 2, c);
                med_inv(blk + T * T + c * c, rec + ys + cs, W / 2, x / 2, y / 2, c);
            }
        }
        double t2 = now();
        if (rep) { te += t1 - t0; td += t2 - t1; }  // first rep warms caches
    }
    // check: every coded tile decodes to the source exactly
    int bad = 0;
    for (int t = 0; t < nt; t++) if (state[t] == 2) {
        int x = (t % tx) * T, y = (t / tx) * T;
        bad += !same(rec + (size_t)y * W + x, W, cur + (size_t)y * W + x, W, T, T);
    }
    printf("{\"skip\": %d, \"copy\": %d, \"coded\": %d, \"bytes\": %zu, \"enc_ms\": %.2f, \"dec_ms\": %.2f, \"lossless_ok\": %s}\n",
           nskip, ncopy, ncoded, bytes, te / (reps - 1), td / (reps - 1), bad ? "false" : "true");
    return 0;
}
