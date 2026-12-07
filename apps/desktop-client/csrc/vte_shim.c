/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Copyright (C) 2026 Mukutist */

#include <gtk/gtk.h>
#include <vte/vte.h>
#include <stdint.h>
#include <stdlib.h>

typedef void (*BdrVteCommitCb)(const char *text, unsigned int size, void *user_data);
typedef void (*BdrDestroyNotify)(void *user_data);

typedef struct {
    BdrVteCommitCb cb;
    void *user_data;
    BdrDestroyNotify destroy_fn;
} BdrCommitClosure;

static void on_vte_commit(VteTerminal *term, gchar *text, guint size, gpointer data) {
    (void)term;
    BdrCommitClosure *cl = (BdrCommitClosure *)data;
    if (cl && cl->cb && text && size > 0) {
        cl->cb((const char *)text, (unsigned int)size, cl->user_data);
    }
}

static void on_closure_destroy(gpointer data, GClosure *closure) {
    (void)closure;
    BdrCommitClosure *cl = (BdrCommitClosure *)data;
    if (cl) {
        if (cl->destroy_fn && cl->user_data) {
            cl->destroy_fn(cl->user_data);
        }
        free(cl);
    }
}

GtkWidget *bdr_vte_new(void) {
    GtkWidget *w = vte_terminal_new();
    if (!w) {
        return NULL;
    }
    VteTerminal *term = VTE_TERMINAL(w);
    vte_terminal_set_scrollback_lines(term, 5000);
    vte_terminal_set_audible_bell(term, FALSE);
    vte_terminal_set_cursor_blink_mode(term, VTE_CURSOR_BLINK_ON);

    GdkRGBA bg = { 11.0f / 255.0f, 18.0f / 255.0f, 32.0f / 255.0f, 1.0f };    /* #0B1220 */
    GdkRGBA fg = { 241.0f / 255.0f, 245.0f / 255.0f, 249.0f / 255.0f, 1.0f }; /* #F1F5F9 */
    GdkRGBA cur = { 56.0f / 255.0f, 189.0f / 255.0f, 248.0f / 255.0f, 1.0f }; /* #38BDF8 */
    vte_terminal_set_color_background(term, &bg);
    vte_terminal_set_color_foreground(term, &fg);
    vte_terminal_set_color_cursor(term, &cur);

    gtk_widget_set_hexpand(w, TRUE);
    gtk_widget_set_vexpand(w, TRUE);
    gtk_widget_set_focusable(w, TRUE);
    return w;
}

void bdr_vte_feed(GtkWidget *w, const uint8_t *data, size_t len) {
    if (!w || !VTE_IS_TERMINAL(w) || !data || len == 0) return;
    if (len > (size_t)G_MAXSSIZE) {
        len = (size_t)G_MAXSSIZE;
    }
    vte_terminal_feed(VTE_TERMINAL(w), (const char *)data, (gssize)len);
}

void bdr_vte_get_grid_size(GtkWidget *w, int *out_cols, int *out_rows) {
    if (!w || !VTE_IS_TERMINAL(w)) {
        if (out_cols) *out_cols = 80;
        if (out_rows) *out_rows = 24;
        return;
    }
    glong c = vte_terminal_get_column_count(VTE_TERMINAL(w));
    glong r = vte_terminal_get_row_count(VTE_TERMINAL(w));
    if (out_cols) *out_cols = (c > 0) ? (int)c : 80;
    if (out_rows) *out_rows = (r > 0) ? (int)r : 24;
}

void bdr_vte_connect_commit(
    GtkWidget *w,
    BdrVteCommitCb cb,
    void *user_data,
    BdrDestroyNotify destroy_fn
) {
    if (!w || !VTE_IS_TERMINAL(w) || !cb) {
        if (destroy_fn && user_data) {
            destroy_fn(user_data);
        }
        return;
    }
    BdrCommitClosure *cl = (BdrCommitClosure *)calloc(1, sizeof(BdrCommitClosure));
    if (!cl) {
        if (destroy_fn && user_data) {
            destroy_fn(user_data);
        }
        return;
    }
    cl->cb = cb;
    cl->user_data = user_data;
    cl->destroy_fn = destroy_fn;

    g_signal_connect_data(
        G_OBJECT(w),
        "commit",
        G_CALLBACK(on_vte_commit),
        cl,
        on_closure_destroy,
        0
    );
}
