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

    ctx->damage = XDamageCreate(dpy, root, XDamageReportBoundingBox);
    XSync(dpy, False);

    if (out_w) *out_w = ctx->width;
    if (out_h) *out_h = ctx->height;
    return ctx;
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
    if (!handle || !out_rgba || !rx || !ry || !rw || !rh) {
        return -1;
    }
    BdrX11Cap *ctx = (BdrX11Cap *)handle;
    size_t needed = (size_t)ctx->width * (size_t)ctx->height * 4;
    if (out_cap < needed) {
        return -1;
    }

    int min_x = ctx->width;
    int min_y = ctx->height;
    int max_x = 0;
    int max_y = 0;
    int had_damage = 0;

    while (XPending(ctx->dpy) > 0) {
        XEvent ev;
        XNextEvent(ctx->dpy, &ev);
        if (ev.type == ctx->damage_event_base + XDamageNotify) {
            XDamageNotifyEvent *dev = (XDamageNotifyEvent *)&ev;
            int x1 = dev->area.x;
            int y1 = dev->area.y;
            int x2 = x1 + (int)dev->area.width;
            int y2 = y1 + (int)dev->area.height;
            if (x1 < 0) x1 = 0;
            if (y1 < 0) y1 = 0;
            if (x2 > ctx->width) x2 = ctx->width;
            if (y2 > ctx->height) y2 = ctx->height;
            if (x2 > x1 && y2 > y1) {
                if (x1 < min_x) min_x = x1;
                if (y1 < min_y) min_y = y1;
                if (x2 > max_x) max_x = x2;
                if (y2 > max_y) max_y = y2;
                had_damage = 1;
            }
        }
    }

    if (had_damage) {
        XDamageSubtract(ctx->dpy, ctx->damage, None, None);
    }

    if (!ctx->initial_sent || force_full) {
        ctx->initial_sent = 1;
        min_x = 0;
        min_y = 0;
        max_x = ctx->width;
        max_y = ctx->height;
        had_damage = 1;
        XDamageSubtract(ctx->dpy, ctx->damage, None, None);
        /* Drain any synthetic damage events queued before initial snapshot */
        while (XPending(ctx->dpy) > 0) {
            XEvent ev;
            XNextEvent(ctx->dpy, &ev);
        }
    }

    if (!had_damage) {
        return 0;
    }

    if (!XShmGetImage(ctx->dpy, ctx->root, ctx->ximg, 0, 0, AllPlanes)) {
        return -2;
    }

    int bpp = ctx->ximg->bits_per_pixel;
    int stride = ctx->ximg->bytes_per_line;
    const uint8_t *src = (const uint8_t *)ctx->ximg->data;

    for (int y = 0; y < ctx->height; ++y) {
        const uint8_t *srow = src + (size_t)y * (size_t)stride;
        uint8_t *drow = out_rgba + (size_t)y * (size_t)ctx->width * 4;
        if (bpp == 32) {
            for (int x = 0; x < ctx->width; ++x) {
                drow[x * 4 + 0] = srow[x * 4 + 2]; /* R */
                drow[x * 4 + 1] = srow[x * 4 + 1]; /* G */
                drow[x * 4 + 2] = srow[x * 4 + 0]; /* B */
                drow[x * 4 + 3] = 255;
            }
        } else {
            for (int x = 0; x < ctx->width; ++x) {
                unsigned long px = XGetPixel(ctx->ximg, x, y);
                drow[x * 4 + 0] = (uint8_t)((px >> 16) & 0xFF);
                drow[x * 4 + 1] = (uint8_t)((px >> 8) & 0xFF);
                drow[x * 4 + 2] = (uint8_t)(px & 0xFF);
                drow[x * 4 + 3] = 255;
            }
        }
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
