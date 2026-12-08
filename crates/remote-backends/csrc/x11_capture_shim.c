/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Copyright (C) 2026 Mukutist */

#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ipc.h>
#include <sys/shm.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XShm.h>
#include <X11/extensions/Xdamage.h>
#include <X11/extensions/Xfixes.h>
#include <X11/extensions/dpms.h>

typedef struct {
    Display *dpy;
    Window root;
    int width;
    int height;
    XImage *ximg;
    XShmSegmentInfo shminfo;
    Damage damage;
    XserverRegion damage_region;
    int damage_event_base;
    int has_xfixes;
    int initial_sent;
} BdrX11Cap;

static int ignore_x11_err(Display *d, XErrorEvent *ev) {
    (void)d;
    (void)ev;
    return 0;
}

static pthread_once_t g_bdr_x11_once = PTHREAD_ONCE_INIT;

void bdr_x11_ensure_threads_init(void) {
    XInitThreads();
    XSetErrorHandler(ignore_x11_err);
}

void *bdr_x11_cap_open(const char *display_name, int *out_w, int *out_h) {
    pthread_once(&g_bdr_x11_once, bdr_x11_ensure_threads_init);
    Display *dpy = XOpenDisplay(display_name);
    if (!dpy) {
        return NULL;
    }
    int dpms_ev = 0, dpms_err = 0;
    if (DPMSQueryExtension(dpy, &dpms_ev, &dpms_err)) {
        DPMSForceLevel(dpy, DPMSModeOn);
    }
    XResetScreenSaver(dpy);

    int dmg_ev = 0, dmg_err = 0;
    if (!XShmQueryExtension(dpy) || !XDamageQueryExtension(dpy, &dmg_ev, &dmg_err)) {
        XCloseDisplay(dpy);
        return NULL;
    }

    int screen = DefaultScreen(dpy);
    Window root = RootWindow(dpy, screen);
    XWindowAttributes attr;
    if (!XGetWindowAttributes(dpy, root, &attr) || attr.width <= 0 || attr.height <= 0) {
        XCloseDisplay(dpy);
        return NULL;
    }

    BdrX11Cap *ctx = (BdrX11Cap *)calloc(1, sizeof(BdrX11Cap));
    if (!ctx) {
        XCloseDisplay(dpy);
        return NULL;
    }
    ctx->dpy = dpy;
    ctx->root = root;
    ctx->width = attr.width;
    ctx->height = attr.height;
    ctx->damage_event_base = dmg_ev;

    int fixes_ev = 0, fixes_err = 0;
    ctx->has_xfixes = XFixesQueryExtension(dpy, &fixes_ev, &fixes_err) ? 1 : 0;

    ctx->ximg = XShmCreateImage(
        dpy,
        attr.visual,
        (unsigned int)attr.depth,
        ZPixmap,
        NULL,
        &ctx->shminfo,
        (unsigned int)ctx->width,
        (unsigned int)ctx->height
    );
    if (!ctx->ximg) {
        free(ctx);
        XCloseDisplay(dpy);
        return NULL;
    }

    size_t shm_bytes = (size_t)ctx->ximg->bytes_per_line * (size_t)ctx->ximg->height;
    ctx->shminfo.shmid = shmget(IPC_PRIVATE, shm_bytes, IPC_CREAT | 0600);
    if (ctx->shminfo.shmid < 0) {
        XDestroyImage(ctx->ximg);
        free(ctx);
        XCloseDisplay(dpy);
        return NULL;
    }

    ctx->shminfo.shmaddr = (char *)shmat(ctx->shminfo.shmid, NULL, 0);
    if (ctx->shminfo.shmaddr == (char *)-1) {
        shmctl(ctx->shminfo.shmid, IPC_RMID, NULL);
        XDestroyImage(ctx->ximg);
        free(ctx);
        XCloseDisplay(dpy);
        return NULL;
    }
    ctx->ximg->data = ctx->shminfo.shmaddr;
    ctx->shminfo.readOnly = False;

    if (!XShmAttach(dpy, &ctx->shminfo)) {
        shmdt(ctx->shminfo.shmaddr);
        shmctl(ctx->shminfo.shmid, IPC_RMID, NULL);
        ctx->ximg->data = NULL;
        XDestroyImage(ctx->ximg);
        free(ctx);
        XCloseDisplay(dpy);
        return NULL;
    }
    XSync(dpy, False);
    /* Mark IPC_RMID immediately after X server attaches so no SHM segment can ever leak on crash */
    shmctl(ctx->shminfo.shmid, IPC_RMID, NULL);

    ctx->damage = XDamageCreate(dpy, root, XDamageReportNonEmpty);
    if (ctx->has_xfixes) {
        ctx->damage_region = XFixesCreateRegion(dpy, NULL, 0);
    }
    XSync(dpy, False);

    if (out_w) *out_w = ctx->width;
    if (out_h) *out_h = ctx->height;
    return ctx;
}

typedef struct {
    int x1;
    int y1;
    int x2;
    int y2;
} BdrBox;

static void convert_bgra_rect_to_rgba(
    const BdrX11Cap *ctx,
    uint8_t *out_rgba,
    int x1,
    int y1,
    int x2,
    int y2
) {
    if (x1 < 0) x1 = 0;
    if (y1 < 0) y1 = 0;
    if (x2 > ctx->width) x2 = ctx->width;
    if (y2 > ctx->height) y2 = ctx->height;
    if (x2 <= x1 || y2 <= y1) return;

    int bpp = ctx->ximg->bits_per_pixel;
    int stride = ctx->ximg->bytes_per_line;
    const uint8_t *src = (const uint8_t *)ctx->ximg->data;

    for (int y = y1; y < y2; ++y) {
        const uint8_t *srow = src + (size_t)y * (size_t)stride;
        uint8_t *drow = out_rgba + (size_t)y * (size_t)ctx->width * 4;
        if (bpp == 32) {
            for (int x = x1; x < x2; ++x) {
                drow[x * 4 + 0] = srow[x * 4 + 2]; /* R */
                drow[x * 4 + 1] = srow[x * 4 + 1]; /* G */
                drow[x * 4 + 2] = srow[x * 4 + 0]; /* B */
                drow[x * 4 + 3] = 255;
            }
        } else {
            for (int x = x1; x < x2; ++x) {
                unsigned long px = XGetPixel(ctx->ximg, x, y);
                drow[x * 4 + 0] = (uint8_t)((px >> 16) & 0xFF);
                drow[x * 4 + 1] = (uint8_t)((px >> 8) & 0xFF);
                drow[x * 4 + 2] = (uint8_t)(px & 0xFF);
                drow[x * 4 + 3] = 255;
            }
        }
    }
}

int bdr_x11_cap_poll_rects(
    void *handle,
    int force_full,
    uint8_t *out_rgba,
    size_t out_cap,
    uint16_t *out_rects_xywh,
    int max_rects,
    int *out_rect_count,
    int *out_is_full
) {
    if (!handle || !out_rgba || !out_rects_xywh || max_rects <= 0 || !out_rect_count || !out_is_full) {
        return -1;
    }
    BdrX11Cap *ctx = (BdrX11Cap *)handle;
    size_t needed = (size_t)ctx->width * (size_t)ctx->height * 4;
    if (out_cap < needed) {
        return -1;
    }

    int had_damage = 0;
    while (XPending(ctx->dpy) > 0) {
        XEvent ev;
        XNextEvent(ctx->dpy, &ev);
        if (ev.type == ctx->damage_event_base + XDamageNotify) {
            had_damage = 1;
        }
    }

    BdrBox clusters[16];
    int cluster_cap = max_rects < 16 ? max_rects : 16;
    int cluster_len = 0;
    int is_full = 0;

    if (!ctx->initial_sent || force_full) {
        ctx->initial_sent = 1;
        is_full = 1;
        XDamageSubtract(ctx->dpy, ctx->damage, None, None);
        while (XPending(ctx->dpy) > 0) {
            XEvent ev;
            XNextEvent(ctx->dpy, &ev);
        }
        clusters[0].x1 = 0;
        clusters[0].y1 = 0;
        clusters[0].x2 = ctx->width;
        clusters[0].y2 = ctx->height;
        cluster_len = 1;
    } else if (had_damage) {
        if (ctx->has_xfixes && ctx->damage_region) {
            XDamageSubtract(ctx->dpy, ctx->damage, None, ctx->damage_region);
            int nboxes = 0;
            XRectangle *boxes = XFixesFetchRegion(ctx->dpy, ctx->damage_region, &nboxes);
            if (boxes && nboxes > 0) {
                const int merge_pad = 32;
                int overflowed = 0;
                int union_x1 = ctx->width, union_y1 = ctx->height, union_x2 = 0, union_y2 = 0;

                for (int i = 0; i < nboxes; ++i) {
                    int bx1 = boxes[i].x;
                    int by1 = boxes[i].y;
                    int bx2 = bx1 + (int)boxes[i].width;
                    int by2 = by1 + (int)boxes[i].height;
                    if (bx1 < 0) bx1 = 0;
                    if (by1 < 0) by1 = 0;
                    if (bx2 > ctx->width) bx2 = ctx->width;
                    if (by2 > ctx->height) by2 = ctx->height;
                    if (bx2 <= bx1 || by2 <= by1) continue;

                    if (bx1 < union_x1) union_x1 = bx1;
                    if (by1 < union_y1) union_y1 = by1;
                    if (bx2 > union_x2) union_x2 = bx2;
                    if (by2 > union_y2) union_y2 = by2;

                    if (overflowed) continue;

                    int merged = 0;
                    for (int c = 0; c < cluster_len; ++c) {
                        if (bx1 <= clusters[c].x2 + merge_pad &&
                            bx2 + merge_pad >= clusters[c].x1 &&
                            by1 <= clusters[c].y2 + merge_pad &&
                            by2 + merge_pad >= clusters[c].y1) {
                            if (bx1 < clusters[c].x1) clusters[c].x1 = bx1;
                            if (by1 < clusters[c].y1) clusters[c].y1 = by1;
                            if (bx2 > clusters[c].x2) clusters[c].x2 = bx2;
                            if (by2 > clusters[c].y2) clusters[c].y2 = by2;
                            merged = 1;
                            break;
                        }
                    }
                    if (!merged) {
                        if (cluster_len < cluster_cap) {
                            clusters[cluster_len].x1 = bx1;
                            clusters[cluster_len].y1 = by1;
                            clusters[cluster_len].x2 = bx2;
                            clusters[cluster_len].y2 = by2;
                            cluster_len++;
                        } else {
                            overflowed = 1;
                        }
                    }
                }
                XFree(boxes);

                if (overflowed && union_x2 > union_x1 && union_y2 > union_y1) {
                    clusters[0].x1 = union_x1;
                    clusters[0].y1 = union_y1;
                    clusters[0].x2 = union_x2;
                    clusters[0].y2 = union_y2;
                    cluster_len = 1;
                } else if (cluster_len > 1) {
                    /* Transitive merge pass ensures zero pairwise overlaps among returned clusters */
                    int merged_any = 1;
                    while (merged_any && cluster_len > 1) {
                        merged_any = 0;
                        for (int a = 0; a < cluster_len && !merged_any; ++a) {
                            for (int b = a + 1; b < cluster_len; ++b) {
                                if (clusters[a].x1 <= clusters[b].x2 + merge_pad &&
                                    clusters[a].x2 + merge_pad >= clusters[b].x1 &&
                                    clusters[a].y1 <= clusters[b].y2 + merge_pad &&
                                    clusters[a].y2 + merge_pad >= clusters[b].y1) {
                                    if (clusters[b].x1 < clusters[a].x1) clusters[a].x1 = clusters[b].x1;
                                    if (clusters[b].y1 < clusters[a].y1) clusters[a].y1 = clusters[b].y1;
                                    if (clusters[b].x2 > clusters[a].x2) clusters[a].x2 = clusters[b].x2;
                                    if (clusters[b].y2 > clusters[a].y2) clusters[a].y2 = clusters[b].y2;
                                    clusters[b] = clusters[cluster_len - 1];
                                    cluster_len--;
                                    merged_any = 1;
                                    break;
                                }
                            }
                        }
                    }

                    uint64_t total_area = 0;
                    for (int c = 0; c < cluster_len; ++c) {
                        total_area += (uint64_t)(clusters[c].x2 - clusters[c].x1) *
                                      (uint64_t)(clusters[c].y2 - clusters[c].y1);
                    }
                    uint64_t screen_area = (uint64_t)ctx->width * (uint64_t)ctx->height;
                    if (total_area > screen_area && union_x2 > union_x1 && union_y2 > union_y1) {
                        clusters[0].x1 = union_x1;
                        clusters[0].y1 = union_y1;
                        clusters[0].x2 = union_x2;
                        clusters[0].y2 = union_y2;
                        cluster_len = 1;
                    }
                }
            } else if (boxes) {
                XFree(boxes);
            }
        } else {
            XDamageSubtract(ctx->dpy, ctx->damage, None, None);
            clusters[0].x1 = 0;
            clusters[0].y1 = 0;
            clusters[0].x2 = ctx->width;
            clusters[0].y2 = ctx->height;
            cluster_len = 1;
        }
    }

    if (cluster_len == 0) {
        *out_rect_count = 0;
        *out_is_full = 0;
        return 0;
    }

    if (!XShmGetImage(ctx->dpy, ctx->root, ctx->ximg, 0, 0, AllPlanes)) {
        return -2;
    }

    if (cluster_len == 1 &&
        clusters[0].x1 == 0 &&
        clusters[0].y1 == 0 &&
        clusters[0].x2 == ctx->width &&
        clusters[0].y2 == ctx->height) {
        is_full = 1;
    }

    for (int c = 0; c < cluster_len; ++c) {
        convert_bgra_rect_to_rgba(
            ctx,
            out_rgba,
            clusters[c].x1,
            clusters[c].y1,
            clusters[c].x2,
            clusters[c].y2
        );
        out_rects_xywh[c * 4 + 0] = (uint16_t)clusters[c].x1;
        out_rects_xywh[c * 4 + 1] = (uint16_t)clusters[c].y1;
        out_rects_xywh[c * 4 + 2] = (uint16_t)(clusters[c].x2 - clusters[c].x1);
        out_rects_xywh[c * 4 + 3] = (uint16_t)(clusters[c].y2 - clusters[c].y1);
    }

    *out_rect_count = cluster_len;
    *out_is_full = is_full;
    return 1;
}

int bdr_x11_cap_poll(
    void *handle,
    int force_full,
    uint8_t *out_rgba,
    size_t out_cap,
    int *rx,
    int *ry,
    int *rw,
    int *rh
) {
    if (!rx || !ry || !rw || !rh) {
        return -1;
    }
    uint16_t rects[16 * 4];
    int count = 0;
    int is_full = 0;
    int rc = bdr_x11_cap_poll_rects(handle, force_full, out_rgba, out_cap, rects, 16, &count, &is_full);
    if (rc <= 0 || count <= 0) {
        return rc;
    }
    int min_x = rects[0];
    int min_y = rects[1];
    int max_x = min_x + rects[2];
    int max_y = min_y + rects[3];
    for (int i = 1; i < count; ++i) {
        int x1 = rects[i * 4 + 0];
        int y1 = rects[i * 4 + 1];
        int x2 = x1 + rects[i * 4 + 2];
        int y2 = y1 + rects[i * 4 + 3];
        if (x1 < min_x) min_x = x1;
        if (y1 < min_y) min_y = y1;
        if (x2 > max_x) max_x = x2;
        if (y2 > max_y) max_y = y2;
    }
    *rx = min_x;
    *ry = min_y;
    *rw = max_x - min_x;
    *rh = max_y - min_y;
    return 1;
}

void bdr_x11_cap_close(void *handle) {
    if (!handle) {
        return;
    }
    BdrX11Cap *ctx = (BdrX11Cap *)handle;
    if (ctx->dpy) {
        if (ctx->damage_region) {
            XFixesDestroyRegion(ctx->dpy, ctx->damage_region);
        }
        if (ctx->damage) {
            XDamageDestroy(ctx->dpy, ctx->damage);
        }
        XShmDetach(ctx->dpy, &ctx->shminfo);
        XSync(ctx->dpy, False);
    }
    if (ctx->shminfo.shmaddr && ctx->shminfo.shmaddr != (char *)-1) {
        shmdt(ctx->shminfo.shmaddr);
    }
    if (ctx->ximg) {
        ctx->ximg->data = NULL;
        XDestroyImage(ctx->ximg);
    }
    if (ctx->dpy) {
        XCloseDisplay(ctx->dpy);
    }
    free(ctx);
}

int bdr_x11_fill_root_rect(int x, int y, int w, int h, uint32_t rgb_hex) {
    Display *dpy = XOpenDisplay(NULL);
    if (!dpy) {
        return -1;
    }
    int scr = DefaultScreen(dpy);
    Window root = RootWindow(dpy, scr);
    GC gc = XCreateGC(dpy, root, 0, NULL);
    XSetForeground(dpy, gc, (unsigned long)rgb_hex);
    XFillRectangle(dpy, root, gc, x, y, (unsigned int)w, (unsigned int)h);
    XFlush(dpy);
    XSync(dpy, False);
    XFreeGC(dpy, gc);
    XCloseDisplay(dpy);
    return 0;
}
