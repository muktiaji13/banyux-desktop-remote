/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Copyright (C) 2026 Mukutist */

#include <stdbool.h>
#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <turbojpeg.h>
#include <wels/codec_api.h>
#include <zstd.h>

int bdr_tj_compress_rgba_ex(
    const uint8_t *rgba,
    int width,
    int pitch,
    int height,
    int use_420,
    int quality,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_len
) {
    if (!rgba || !out_buf || !out_len || width <= 0 || height <= 0) {
        return -1;
    }
    tjhandle h = tjInitCompress();
    if (!h) {
        return -2;
    }
    unsigned char *jpeg_buf = NULL;
    unsigned long jpeg_size = 0;
    int subsamp = use_420 ? TJSAMP_420 : TJSAMP_444;
    int rc = tjCompress2(
        h,
        rgba,
        width,
        pitch,
        height,
        TJPF_RGBA,
        &jpeg_buf,
        &jpeg_size,
        subsamp,
        quality,
        TJFLAG_FASTDCT
    );
    if (rc != 0 || !jpeg_buf || (size_t)jpeg_size > out_cap) {
        if (jpeg_buf) {
            tjFree(jpeg_buf);
        }
        tjDestroy(h);
        return -3;
    }
    memcpy(out_buf, jpeg_buf, (size_t)jpeg_size);
    *out_len = (size_t)jpeg_size;
    tjFree(jpeg_buf);
    tjDestroy(h);
    return 0;
}

int bdr_tj_compress_rgba(
    const uint8_t *rgba,
    int width,
    int pitch,
    int height,
    int quality,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_len
) {
    return bdr_tj_compress_rgba_ex(rgba, width, pitch, height, 0, quality, out_buf, out_cap, out_len);
}

int bdr_tj_decompress_rgba(
    const uint8_t *jpeg_buf,
    size_t jpeg_len,
    uint8_t *out_rgba,
    int expected_w,
    int expected_h
) {
    if (!jpeg_buf || !out_rgba || expected_w <= 0 || expected_h <= 0) {
        return -1;
    }
    tjhandle h = tjInitDecompress();
    if (!h) {
        return -2;
    }
    int w = 0, ht = 0, subsamp = 0, colorspace = 0;
    if (tjDecompressHeader3(h, jpeg_buf, (unsigned long)jpeg_len, &w, &ht, &subsamp, &colorspace) != 0) {
        tjDestroy(h);
        return -3;
    }
    if (w != expected_w || ht != expected_h) {
        tjDestroy(h);
        return -4;
    }
    int rc = tjDecompress2(
        h,
        jpeg_buf,
        (unsigned long)jpeg_len,
        out_rgba,
        w,
        w * 4,
        ht,
        TJPF_RGBA,
        TJFLAG_FASTDCT
    );
    tjDestroy(h);
    return rc == 0 ? 0 : -5;
}

int bdr_zstd_compress_buf(
    const uint8_t *src,
    size_t src_len,
    uint8_t *dst,
    size_t dst_cap,
    size_t *out_len
) {
    size_t res = ZSTD_compress(dst, dst_cap, src, src_len, 1);
    if (ZSTD_isError(res)) {
        return -1;
    }
    *out_len = res;
    return 0;
}

int bdr_zstd_decompress_buf(
    const uint8_t *src,
    size_t src_len,
    uint8_t *dst,
    size_t dst_cap,
    size_t *out_len
) {
    size_t res = ZSTD_decompress(dst, dst_cap, src, src_len);
    if (ZSTD_isError(res)) {
        return -1;
    }
    *out_len = res;
    return 0;
}

typedef struct {
    ISVCEncoder *enc;
    int width;
    int height;
    uint8_t *i420_buf;
} BdrH264Enc;

static void rgba_to_i420(const uint8_t *rgba, int w, int h, uint8_t *y_plane, uint8_t *u_plane, uint8_t *v_plane) {
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            const uint8_t *px = rgba + ((size_t)y * (size_t)w + (size_t)x) * 4;
            int r = px[0];
            int g = px[1];
            int b = px[2];
            int yv = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            if (yv < 0) yv = 0;
            if (yv > 255) yv = 255;
            y_plane[y * w + x] = (uint8_t)yv;
            if ((y & 1) == 0 && (x & 1) == 0) {
                int uv = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
                int vv = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
                if (uv < 0) uv = 0;
                if (uv > 255) uv = 255;
                if (vv < 0) vv = 0;
                if (vv > 255) vv = 255;
                int cidx = (y / 2) * (w / 2) + (x / 2);
                u_plane[cidx] = (uint8_t)uv;
                v_plane[cidx] = (uint8_t)vv;
            }
        }
    }
}

void *bdr_h264_enc_open(int width, int height, int fps, int bitrate_bps) {
    if (width <= 0 || height <= 0 || (width & 1) != 0 || (height & 1) != 0) {
        return NULL;
    }
    ISVCEncoder *enc = NULL;
    if (WelsCreateSVCEncoder(&enc) != 0 || !enc) {
        return NULL;
    }
    int log_level = WELS_LOG_QUIET;
    (*enc)->SetOption(enc, ENCODER_OPTION_TRACE_LEVEL, &log_level);

    SEncParamBase param;
    memset(&param, 0, sizeof(param));
    param.iUsageType = CAMERA_VIDEO_REAL_TIME;
    param.fMaxFrameRate = (float)(fps > 0 ? fps : 20);
    param.iPicWidth = width;
    param.iPicHeight = height;
    param.iTargetBitrate = bitrate_bps > 0 ? bitrate_bps : 1500000;
    param.iRCMode = RC_BITRATE_MODE;

    if ((*enc)->Initialize(enc, &param) != 0) {
        WelsDestroySVCEncoder(enc);
        return NULL;
    }

    size_t i420_bytes = (size_t)width * (size_t)height * 3 / 2;
    uint8_t *i420 = (uint8_t *)malloc(i420_bytes);
    if (!i420) {
        (*enc)->Uninitialize(enc);
        WelsDestroySVCEncoder(enc);
        return NULL;
    }

    BdrH264Enc *ctx = (BdrH264Enc *)malloc(sizeof(BdrH264Enc));
    if (!ctx) {
        free(i420);
        (*enc)->Uninitialize(enc);
        WelsDestroySVCEncoder(enc);
        return NULL;
    }
    ctx->enc = enc;
    ctx->width = width;
    ctx->height = height;
    ctx->i420_buf = i420;
    return ctx;
}

int bdr_h264_enc_encode(
    void *handle,
    const uint8_t *rgba,
    int force_idr,
    uint8_t *out_buf,
    size_t out_cap,
    size_t *out_len
) {
    if (!handle || !rgba || !out_buf || !out_len) {
        return -1;
    }
    BdrH264Enc *ctx = (BdrH264Enc *)handle;
    if (force_idr) {
        (*ctx->enc)->ForceIntraFrame(ctx->enc, true);
    }

    int w = ctx->width;
    int h = ctx->height;
    uint8_t *y_p = ctx->i420_buf;
    uint8_t *u_p = y_p + (size_t)w * (size_t)h;
    uint8_t *v_p = u_p + (size_t)(w / 2) * (size_t)(h / 2);
    rgba_to_i420(rgba, w, h, y_p, u_p, v_p);

    SSourcePicture pic;
    memset(&pic, 0, sizeof(pic));
    pic.iPicWidth = w;
    pic.iPicHeight = h;
    pic.iColorFormat = videoFormatI420;
    pic.iStride[0] = w;
    pic.iStride[1] = w / 2;
    pic.iStride[2] = w / 2;
    pic.pData[0] = y_p;
    pic.pData[1] = u_p;
    pic.pData[2] = v_p;

    SFrameBSInfo bs;
    memset(&bs, 0, sizeof(bs));
    if ((*ctx->enc)->EncodeFrame(ctx->enc, &pic, &bs) != 0) {
        return -2;
    }

    size_t written = 0;
    for (int i = 0; i < bs.iLayerNum; ++i) {
        const SLayerBSInfo *layer = &bs.sLayerInfo[i];
        if (!layer->pBsBuf || layer->iNalCount < 0) {
            continue;
        }
        size_t layer_size = 0;
        for (int n = 0; n < layer->iNalCount; ++n) {
            int nal_bytes = layer->pNalLengthInByte[n];
            if (nal_bytes < 0 || (size_t)nal_bytes > out_cap - layer_size) {
                return -3;
            }
            layer_size += (size_t)nal_bytes;
        }
        if (layer_size > out_cap - written) {
            return -3;
        }
        memcpy(out_buf + written, layer->pBsBuf, layer_size);
        written += layer_size;
    }
    *out_len = written;
    return 0;
}

void bdr_h264_enc_close(void *handle) {
    if (!handle) {
        return;
    }
    BdrH264Enc *ctx = (BdrH264Enc *)handle;
    if (ctx->enc) {
        (*ctx->enc)->Uninitialize(ctx->enc);
        WelsDestroySVCEncoder(ctx->enc);
    }
    free(ctx->i420_buf);
    free(ctx);
}

typedef struct {
    ISVCDecoder *dec;
} BdrH264Dec;

void *bdr_h264_dec_open(void) {
    ISVCDecoder *dec = NULL;
    if (WelsCreateDecoder(&dec) != 0 || !dec) {
        return NULL;
    }
    int log_level = WELS_LOG_QUIET;
    (*dec)->SetOption(dec, DECODER_OPTION_TRACE_LEVEL, &log_level);

    SDecodingParam param;
    memset(&param, 0, sizeof(param));
    param.sVideoProperty.eVideoBsType = VIDEO_BITSTREAM_AVC;
    if ((*dec)->Initialize(dec, &param) != 0) {
        WelsDestroyDecoder(dec);
        return NULL;
    }
    BdrH264Dec *ctx = (BdrH264Dec *)malloc(sizeof(BdrH264Dec));
    if (!ctx) {
        (*dec)->Uninitialize(dec);
        WelsDestroyDecoder(dec);
        return NULL;
    }
    ctx->dec = dec;
    return ctx;
}

int bdr_h264_dec_decode(
    void *handle,
    const uint8_t *nal_buf,
    size_t nal_len,
    uint8_t *out_rgba,
    size_t out_cap,
    int *out_w,
    int *out_h
) {
    if (!handle || !nal_buf || !out_rgba || !out_w || !out_h || nal_len > (size_t)INT_MAX) {
        return -1;
    }
    BdrH264Dec *ctx = (BdrH264Dec *)handle;
    unsigned char *dst_planes[3] = {NULL, NULL, NULL};
    SBufferInfo info;
    memset(&info, 0, sizeof(info));

    DECODING_STATE st = (*ctx->dec)->DecodeFrameNoDelay(
        ctx->dec,
        nal_buf,
        (int)nal_len,
        dst_planes,
        &info
    );
    if (st != dsErrorFree && info.iBufferStatus != 1) {
        return -2;
    }
    if (info.iBufferStatus != 1 || !dst_planes[0] || !dst_planes[1] || !dst_planes[2]) {
        return -3;
    }

    int w = info.UsrData.sSystemBuffer.iWidth;
    int h = info.UsrData.sSystemBuffer.iHeight;
    int y_stride = info.UsrData.sSystemBuffer.iStride[0];
    int uv_stride = info.UsrData.sSystemBuffer.iStride[1];

    if (w <= 0 || h <= 0 || (size_t)w * (size_t)h * 4 > out_cap) {
        return -4;
    }

    for (int y = 0; y < h; ++y) {
        const uint8_t *y_row = dst_planes[0] + y * y_stride;
        const uint8_t *u_row = dst_planes[1] + (y / 2) * uv_stride;
        const uint8_t *v_row = dst_planes[2] + (y / 2) * uv_stride;
        for (int x = 0; x < w; ++x) {
            int c = (int)y_row[x] - 16;
            int d = (int)u_row[x / 2] - 128;
            int e = (int)v_row[x / 2] - 128;
            if (c < 0) c = 0;
            int r = (298 * c + 409 * e + 128) >> 8;
            int g = (298 * c - 100 * d - 208 * e + 128) >> 8;
            int b = (298 * c + 516 * d + 128) >> 8;
            if (r < 0) r = 0; else if (r > 255) r = 255;
            if (g < 0) g = 0; else if (g > 255) g = 255;
            if (b < 0) b = 0; else if (b > 255) b = 255;

            uint8_t *px = out_rgba + ((size_t)y * (size_t)w + (size_t)x) * 4;
            px[0] = (uint8_t)r;
            px[1] = (uint8_t)g;
            px[2] = (uint8_t)b;
            px[3] = 255;
        }
    }

    *out_w = w;
    *out_h = h;
    return 0;
}

void bdr_h264_dec_close(void *handle) {
    if (!handle) {
        return;
    }
    BdrH264Dec *ctx = (BdrH264Dec *)handle;
    if (ctx->dec) {
        (*ctx->dec)->Uninitialize(ctx->dec);
        WelsDestroyDecoder(ctx->dec);
    }
    free(ctx);
}
