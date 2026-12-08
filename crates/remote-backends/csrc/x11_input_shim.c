/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Copyright (C) 2026 Mukutist */

#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <X11/extensions/XTest.h>
#include <X11/extensions/dpms.h>

typedef struct {
    Display *dpy;
    int screen;
    int width;
    int height;
    int scratch_keycode;
} BdrX11InputCtx;

extern void bdr_x11_ensure_threads_init(void);

void *bdr_x11_in_open(const char *display_name, int *out_w, int *out_h) {
    bdr_x11_ensure_threads_init();
    Display *dpy = XOpenDisplay(display_name);
    if (!dpy) {
        return NULL;
    }

    int ev_base = 0, err_base = 0, maj = 0, min = 0;
    if (!XTestQueryExtension(dpy, &ev_base, &err_base, &maj, &min)) {
        XCloseDisplay(dpy);
        return NULL;
    }

    int dpms_ev = 0, dpms_err = 0;
    if (DPMSQueryExtension(dpy, &dpms_ev, &dpms_err)) {
        DPMSForceLevel(dpy, DPMSModeOn);
    }
    XResetScreenSaver(dpy);

    int screen = DefaultScreen(dpy);
    int w = DisplayWidth(dpy, screen);
    int h = DisplayHeight(dpy, screen);
    if (w <= 0 || h <= 0) {
        XCloseDisplay(dpy);
        return NULL;
    }

    BdrX11InputCtx *ctx = (BdrX11InputCtx *)calloc(1, sizeof(BdrX11InputCtx));
    if (!ctx) {
        XCloseDisplay(dpy);
        return NULL;
    }
    ctx->dpy = dpy;
    ctx->screen = screen;
    ctx->width = w;
    ctx->height = h;
    if (out_w) *out_w = w;
    if (out_h) *out_h = h;
    XSync(dpy, False);
    return ctx;
}

int bdr_x11_in_move_norm(void *handle, int x_norm, int y_norm) {
    if (!handle) return -1;
    BdrX11InputCtx *ctx = (BdrX11InputCtx *)handle;
    if (x_norm < 0) x_norm = 0;
    if (x_norm > 65535) x_norm = 65535;
    if (y_norm < 0) y_norm = 0;
    if (y_norm > 65535) y_norm = 65535;

    int max_x = ctx->width > 1 ? (ctx->width - 1) : 0;
    int max_y = ctx->height > 1 ? (ctx->height - 1) : 0;
    int px = (int)(((int64_t)x_norm * max_x + 32767) / 65535);
    int py = (int)(((int64_t)y_norm * max_y + 32767) / 65535);

    if (!XTestFakeMotionEvent(ctx->dpy, ctx->screen, px, py, CurrentTime)) {
        return -2;
    }
    XSync(ctx->dpy, False);
    return 0;
}

int bdr_x11_in_button(void *handle, unsigned int button, int pressed) {
    if (!handle || button < 1 || button > 9) return -1;
    BdrX11InputCtx *ctx = (BdrX11InputCtx *)handle;
    if (!XTestFakeButtonEvent(ctx->dpy, button, pressed ? True : False, CurrentTime)) {
        return -2;
    }
    XSync(ctx->dpy, False);
    return 0;
}

int bdr_x11_in_keysym(
    void *handle,
    unsigned long keysym,
    int pressed,
    unsigned int *out_keycode
) {
    if (!handle) return -1;
    BdrX11InputCtx *ctx = (BdrX11InputCtx *)handle;
    KeyCode kc = XKeysymToKeycode(ctx->dpy, (KeySym)keysym);
    if (kc == 0) {
        return -2;
    }
    if (out_keycode) {
        *out_keycode = (unsigned int)kc;
    }
    if (!XTestFakeKeyEvent(ctx->dpy, (unsigned int)kc, pressed ? True : False, CurrentTime)) {
        return -3;
    }
    XSync(ctx->dpy, False);
    return 0;
}

int bdr_x11_in_keycode(void *handle, unsigned int keycode, int pressed) {
    if (!handle || keycode == 0) return -1;
    BdrX11InputCtx *ctx = (BdrX11InputCtx *)handle;
    if (!XTestFakeKeyEvent(ctx->dpy, keycode, pressed ? True : False, CurrentTime)) {
        return -2;
    }
    XSync(ctx->dpy, False);
    return 0;
}

static int find_or_bind_scratch_keycode(BdrX11InputCtx *ctx, KeySym ks) {
    if (ctx->scratch_keycode == 0) {
        int min_kc = 8, max_kc = 255;
        XDisplayKeycodes(ctx->dpy, &min_kc, &max_kc);
        for (int kc = max_kc; kc >= min_kc; --kc) {
            int syms_per_kc = 0;
            KeySym *map = XGetKeyboardMapping(ctx->dpy, (KeyCode)kc, 1, &syms_per_kc);
            int empty = 1;
            if (map) {
                for (int i = 0; i < syms_per_kc; ++i) {
                    if (map[i] != NoSymbol) {
                        empty = 0;
                        break;
                    }
                }
                XFree(map);
            }
            if (empty) {
                ctx->scratch_keycode = kc;
                break;
            }
        }
    }
    if (ctx->scratch_keycode == 0) {
        return 0;
    }
    KeySym syms[2] = { ks, ks };
    XChangeKeyboardMapping(ctx->dpy, ctx->scratch_keycode, 2, syms, 1);
    XSync(ctx->dpy, False);
    return ctx->scratch_keycode;
}

int bdr_x11_in_key_tap(
    void *handle,
    unsigned long keysym,
    const unsigned long *mods,
    int mod_count
) {
    if (!handle || mod_count < 0 || mod_count > 8) return -1;
    BdrX11InputCtx *ctx = (BdrX11InputCtx *)handle;

    KeySym target_ks = (KeySym)keysym;
    KeyCode kc = XKeysymToKeycode(ctx->dpy, target_ks);
    int need_auto_shift = 0;

    if (kc != 0) {
        int syms_per_kc = 0;
        KeySym *map = XGetKeyboardMapping(ctx->dpy, kc, 1, &syms_per_kc);
        if (map) {
            if (syms_per_kc >= 2 && map[0] != target_ks && map[1] == target_ks) {
                need_auto_shift = 1;
            }
            XFree(map);
        }
    } else {
        int scratch = find_or_bind_scratch_keycode(ctx, target_ks);
        if (scratch <= 0) {
            return -2;
        }
        kc = (KeyCode)scratch;
    }

    unsigned int active_mods[10];
    int active_mod_len = 0;
    int has_shift = 0;
    KeyCode shift_kc = XKeysymToKeycode(ctx->dpy, XK_Shift_L);

    for (int i = 0; i < mod_count; ++i) {
        KeyCode mkc = XKeysymToKeycode(ctx->dpy, (KeySym)mods[i]);
        if (mkc != 0) {
            if (mkc == shift_kc) {
                has_shift = 1;
            }
            active_mods[active_mod_len++] = (unsigned int)mkc;
        }
    }
    if (need_auto_shift && !has_shift && shift_kc != 0) {
        active_mods[active_mod_len++] = (unsigned int)shift_kc;
    }

    for (int i = 0; i < active_mod_len; ++i) {
        if (!XTestFakeKeyEvent(ctx->dpy, active_mods[i], True, CurrentTime)) {
            for (int j = i - 1; j >= 0; --j) {
                XTestFakeKeyEvent(ctx->dpy, active_mods[j], False, CurrentTime);
            }
            XSync(ctx->dpy, False);
            return -3;
        }
    }
    if (!XTestFakeKeyEvent(ctx->dpy, (unsigned int)kc, True, CurrentTime)) {
        for (int i = active_mod_len - 1; i >= 0; --i) {
            XTestFakeKeyEvent(ctx->dpy, active_mods[i], False, CurrentTime);
        }
        XSync(ctx->dpy, False);
        return -3;
    }
    XTestFakeKeyEvent(ctx->dpy, (unsigned int)kc, False, CurrentTime);
    for (int i = active_mod_len - 1; i >= 0; --i) {
        XTestFakeKeyEvent(ctx->dpy, active_mods[i], False, CurrentTime);
    }
    XSync(ctx->dpy, False);
    return 0;
}

void bdr_x11_in_close(void *handle) {
    if (!handle) return;
    BdrX11InputCtx *ctx = (BdrX11InputCtx *)handle;
    if (ctx->dpy) {
        XSync(ctx->dpy, False);
        XCloseDisplay(ctx->dpy);
        ctx->dpy = NULL;
    }
    free(ctx);
}

int bdr_x11_query_input_state(
    unsigned long keysym,
    int *out_x,
    int *out_y,
    unsigned int *out_mask,
    int *out_key_down
) {
    Display *dpy = XOpenDisplay(NULL);
    if (!dpy) return -1;

    Window root_ret = None, child_ret = None;
    int rx = 0, ry = 0, wx = 0, wy = 0;
    unsigned int mask = 0;
    if (!XQueryPointer(dpy, DefaultRootWindow(dpy), &root_ret, &child_ret, &rx, &ry, &wx, &wy, &mask)) {
        XCloseDisplay(dpy);
        return -2;
    }

    int key_down = 0;
    KeyCode kc = XKeysymToKeycode(dpy, (KeySym)keysym);
    if (kc != 0) {
        char keymap[32];
        memset(keymap, 0, sizeof(keymap));
        XQueryKeymap(dpy, keymap);
        unsigned int byte_idx = ((unsigned int)kc) >> 3;
        unsigned int bit_idx = ((unsigned int)kc) & 7u;
        if (byte_idx < 32 && (keymap[byte_idx] & (1 << bit_idx)) != 0) {
            key_down = 1;
        }
    }

    if (out_x) *out_x = rx;
    if (out_y) *out_y = ry;
    if (out_mask) *out_mask = mask;
    if (out_key_down) *out_key_down = key_down;
    XCloseDisplay(dpy);
    return 0;
}
