// VAAPI decode through libavcodec, read back as NV12.
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/pixdesc.h>
#include <string.h>

typedef struct { AVCodecContext *ctx; AVPacket *pkt; AVFrame *hw, *got; } Dec;
typedef struct { uint8_t *y, *uv; int ypitch, uvpitch, w, h; AVFrame *frame; } Pic;

static enum AVPixelFormat vaapi_only(AVCodecContext *c, const enum AVPixelFormat *f) {
    (void)c;
    for (; *f != AV_PIX_FMT_NONE; f++) if (*f == AV_PIX_FMT_VAAPI) return *f;
    return AV_PIX_FMT_NONE; // the GPU or driver can't decode this stream
}

void sb_close(Dec *d) {
    if (!d) return;
    avcodec_free_context(&d->ctx);
    av_packet_free(&d->pkt);
    av_frame_free(&d->hw);
    av_frame_free(&d->got);
    av_free(d);
}

Dec *sb_open(const char *name, int *err) {
    const AVCodec *codec = avcodec_find_decoder_by_name(name);
    if (!codec) { *err = AVERROR_DECODER_NOT_FOUND; return NULL; }
    Dec *d = av_mallocz(sizeof *d);
    if (!d) { *err = AVERROR(ENOMEM); return NULL; }
    d->ctx = avcodec_alloc_context3(codec);
    d->pkt = av_packet_alloc();
    d->hw = av_frame_alloc();
    d->got = av_frame_alloc();
    if (!d->ctx || !d->pkt || !d->hw || !d->got) { *err = AVERROR(ENOMEM); sb_close(d); return NULL; }
    d->ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    d->ctx->thread_count = 1;
    d->ctx->get_format = vaapi_only;
    *err = av_hwdevice_ctx_create(&d->ctx->hw_device_ctx, AV_HWDEVICE_TYPE_VAAPI, NULL, NULL, 0);
    if (*err >= 0) *err = avcodec_open2(d->ctx, codec, NULL);
    if (*err < 0) { sb_close(d); return NULL; }
    return d;
}

void sb_pic_free(Pic *p) { av_frame_free(&p->frame); }

// One access unit in, the newest picture out. 1 = picture, 0 = none yet, <0 = error.
int sb_decode(Dec *d, const uint8_t *data, int n, Pic *out) {
    int r = av_new_packet(d->pkt, n);
    if (r < 0) return r;
    memcpy(d->pkt->data, data, n);
    r = avcodec_send_packet(d->ctx, d->pkt);
    av_packet_unref(d->pkt);
    if (r < 0) return r;
    int have = 0;
    while ((r = avcodec_receive_frame(d->ctx, d->got)) >= 0) {
        av_frame_unref(d->hw);
        av_frame_move_ref(d->hw, d->got);
        have = 1;
    }
    if (r != AVERROR(EAGAIN)) return r;
    if (!have) return 0;
    AVFrame *f = av_frame_alloc();
    if (!f) return AVERROR(ENOMEM);
    f->format = AV_PIX_FMT_NV12;
    // ponytail: copies the picture to RAM and back; import the VAAPI surface as a dmabuf texture if this proves too slow.
    r = av_hwframe_transfer_data(f, d->hw, 0);
    if (r < 0) { av_frame_free(&f); return r; }
    *out = (Pic){ f->data[0], f->data[1], f->linesize[0], f->linesize[1], d->hw->width, d->hw->height, f };
    return 1;
}

void sb_error(int err, char *buf, int n) { av_strerror(err, buf, n); }
