#define _GNU_SOURCE
#include "linux_desktop_bridge.h"
#include "wlr_layer_shell_protocol.h"

#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <math.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include <cairo/cairo.h>
#include <gdk/gdk.h>
#include <gdk/gdkx.h>
#include <gio/gio.h>
#include <gtk/gtk.h>
#include <pango/pangocairo.h>

#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <X11/extensions/XTest.h>
#include <X11/extensions/Xfixes.h>
#include <X11/extensions/shape.h>

typedef struct VfRgba {
    double r;
    double g;
    double b;
    double a;
} VfRgba;

typedef struct VfThemeTokens {
    VfRgba surface_hud;
    VfRgba border_hairline;
    VfRgba border_specular;
    VfRgba ink_primary;
    VfRgba ink_secondary;
    VfRgba ink_ghost;
    VfRgba signal_rec;
    VfRgba signal_rec_soft;
    VfRgba signal_locked;
    VfRgba signal_polish;
    VfRgba signal_ok;
} VfThemeTokens;

static const char *VF_SNI_INTROSPECTION_XML =
    "<node>"
    "  <interface name='org.kde.StatusNotifierItem'>"
    "    <method name='Activate'>"
    "      <arg name='x' type='i' direction='in'/>"
    "      <arg name='y' type='i' direction='in'/>"
    "    </method>"
    "    <method name='SecondaryActivate'>"
    "      <arg name='x' type='i' direction='in'/>"
    "      <arg name='y' type='i' direction='in'/>"
    "    </method>"
    "    <method name='ContextMenu'>"
    "      <arg name='x' type='i' direction='in'/>"
    "      <arg name='y' type='i' direction='in'/>"
    "    </method>"
    "    <property name='Category' type='s' access='read'/>"
    "    <property name='Id' type='s' access='read'/>"
    "    <property name='Title' type='s' access='read'/>"
    "    <property name='Status' type='s' access='read'/>"
    "    <property name='IconName' type='s' access='read'/>"
    "    <property name='ItemIsMenu' type='b' access='read'/>"
    "    <signal name='NewTitle'/>"
    "    <signal name='NewIcon'/>"
    "    <signal name='NewStatus'>"
    "      <arg name='status' type='s'/>"
    "    </signal>"
    "  </interface>"
    "</node>";

typedef struct VfWaylandShmSlot {
    struct wl_buffer *buffer;
    void *data;
    size_t byte_len;
    uint16_t width;
    uint16_t height;
    bool busy;
} VfWaylandShmSlot;

typedef struct VfDesktopState {
    bool initialized;
    uint32_t backend_tag;
    GtkWidget *window;
    GtkWidget *canvas;
    struct wl_display *wl_dpy;
    struct wl_registry *wl_reg;
    struct wl_compositor *wl_comp;
    struct wl_shm *wl_shm;
    struct zwlr_layer_shell_v1 *wl_layer_shell;
    struct wl_surface *wl_surf;
    struct zwlr_layer_surface_v1 *wl_layer_surf;
    bool wl_configured;
    bool wl_closed;
    uint32_t wl_last_serial;
    VfWaylandShmSlot wl_slots[2];
    VfHudSnapshot snapshot;
    uint16_t applied_w;
    uint16_t applied_h;
    bool light_theme;
    bool reduced_transparency;
    bool high_contrast;
    GDBusConnection *dbus_conn;
    GDBusNodeInfo *sni_node_info;
    guint sni_reg_id;
    guint sni_bus_owner_id;
    char sni_icon_name[64];
    char sni_title[128];
    char sni_status[32];
    bool gtk_ready;
    GtkWidget *tray_menu;
    gint tray_popup_x;
    gint tray_popup_y;
    bool tray_suppress_cb;
    uint32_t bean_phase_tag;
    bool bean_hot_mic_standby;
    int32_t bean_battery_pct;
    char bean_status_utf8[VF_BEAN_STATUS_UTF8_CAP];
    uint32_t tray_actions[32];
    size_t tray_action_head;
    size_t tray_action_count;
    VfLinuxDebugInspectorCommand inspector_cmds[16];
    size_t inspector_cmd_head;
    size_t inspector_cmd_count;
    VfLinuxDebugInspectorState debug_state;
    VfLinuxDebugUtteranceRow debug_rows[VF_LINUX_DEBUG_MAX_ROWS];
    size_t debug_row_count;
    GtkWidget *debug_window;
    GtkWidget *debug_version_label;
    GtkWidget *debug_hw_label;
    GtkWidget *debug_session_label;
    GtkWidget *debug_rms_label;
    GtkWidget *debug_bean_label;
    GtkWidget *debug_asr_combo;
    GtkWidget *debug_asr_badge_label;
    GtkWidget *debug_qwen_switch;
    GtkWidget *debug_qwen_combo;
    GtkWidget *debug_qwen_backend_combo;
    GtkWidget *debug_qwen_badge_label;
    GtkWidget *debug_dl_asr_0_6b_btn;
    GtkWidget *debug_dl_asr_1_7b_btn;
    GtkWidget *debug_dl_qwen_2b_btn;
    GtkWidget *debug_dl_qwen_4b_btn;
    GtkListStore *debug_list_store;
    GtkWidget *debug_tree_view;
    GtkWidget *debug_detail_meta_label;
    GtkWidget *debug_detail_raw_label;
    GtkWidget *debug_detail_polished_label;
    GtkWidget *debug_expected_entry;
    GtkWidget *debug_magpie_url_entry;
    GtkWidget *debug_magpie_models_entry;
    GtkWidget *debug_run_eval_btn;
    GtkWidget *debug_open_chart_btn;
    GtkListStore *debug_eval_list_store;
    GtkWidget *debug_eval_tree_view;
    GtkWidget *debug_error_tag_combo;
    GtkWidget *debug_error_tags_entry;
    GtkWidget *debug_include_ctx_check;
    GtkWidget *debug_hf_repo_entry;
    GtkWidget *debug_save_case_btn;
    GtkWidget *debug_upload_hf_btn;
    GtkWidget *debug_play_btn;
    GtkWidget *debug_clear_btn;
    GtkWidget *debug_workbench_status_label;
    bool debug_suppress_cb;
    bool debug_workbench_seeded;
    uint64_t debug_selected_id;
    uint64_t debug_loaded_entry_id;
    char debug_selected_wav_path[VF_LINUX_DEBUG_PATH_CAP];
    char debug_selected_chart_html_path[VF_LINUX_DEBUG_PATH_CAP];
} VfDesktopState;

static VfDesktopState g_desktop = {0};

static bool str_contains_ascii_ci(const char *haystack, const char *needle) {
    if (!haystack || !needle || needle[0] == '\0') {
        return false;
    }
    size_t nlen = strlen(needle);
    for (const char *p = haystack; *p != '\0'; ++p) {
        size_t i = 0;
        while (i < nlen && p[i] != '\0' &&
               tolower((unsigned char)p[i]) == tolower((unsigned char)needle[i])) {
            ++i;
        }
        if (i == nlen) {
            return true;
        }
    }
    return false;
}

uint32_t vf_linux_classify_hud_backend(
    const char *wayland_display,
    const char *x11_display,
    bool layer_shell_supported
) {
    bool has_wayland = wayland_display && wayland_display[0] != '\0';
    bool has_x11 = x11_display && x11_display[0] != '\0';

    if (has_wayland) {
        return layer_shell_supported
            ? VF_LINUX_HUD_WAYLAND_LAYER_SHELL
            : VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND;
    }

    if (has_x11) {
        return VF_LINUX_HUD_X11_OVERRIDE_REDIRECT;
    }

    return VF_LINUX_HUD_NONE;
}

static VfRgba rgba_u8(uint8_t r, uint8_t g, uint8_t b, double a) {
    VfRgba out;
    out.r = (double)r / 255.0;
    out.g = (double)g / 255.0;
    out.b = (double)b / 255.0;
    out.a = a;
    return out;
}

static VfThemeTokens select_tokens(bool light, bool reduced_transparency, bool high_contrast) {
    VfThemeTokens t;
    if (light) {
        t.surface_hud = reduced_transparency ? rgba_u8(246, 245, 244, 1.0) : rgba_u8(248, 248, 246, 0.78);
        t.border_hairline = high_contrast ? rgba_u8(24, 27, 32, 0.90) : rgba_u8(28, 30, 34, 0.09);
        t.border_specular = rgba_u8(255, 255, 255, 0.65);
        t.ink_primary = rgba_u8(24, 27, 32, 1.0);
        t.ink_secondary = high_contrast ? rgba_u8(24, 27, 32, 1.0) : rgba_u8(55, 59, 67, 0.72);
        t.ink_ghost = rgba_u8(64, 69, 79, 0.52);
        t.signal_rec = rgba_u8(237, 70, 44, 1.0);
        t.signal_rec_soft = rgba_u8(237, 70, 44, 0.14);
        t.signal_locked = rgba_u8(242, 143, 13, 1.0);
        t.signal_polish = rgba_u8(25, 147, 200, 1.0);
        t.signal_ok = rgba_u8(37, 157, 101, 1.0);
    } else {
        t.surface_hud = reduced_transparency ? rgba_u8(27, 29, 34, 1.0) : rgba_u8(25, 27, 31, 0.76);
        t.border_hairline = high_contrast ? rgba_u8(244, 243, 241, 0.90) : rgba_u8(255, 255, 255, 0.12);
        t.border_specular = rgba_u8(255, 255, 255, 0.16);
        t.ink_primary = rgba_u8(244, 243, 241, 1.0);
        t.ink_secondary = high_contrast ? rgba_u8(244, 243, 241, 1.0) : rgba_u8(213, 210, 205, 0.74);
        t.ink_ghost = rgba_u8(188, 185, 179, 0.50);
        t.signal_rec = rgba_u8(245, 86, 61, 1.0);
        t.signal_rec_soft = rgba_u8(245, 86, 61, 0.18);
        t.signal_locked = rgba_u8(248, 164, 37, 1.0);
        t.signal_polish = rgba_u8(56, 185, 240, 1.0);
        t.signal_ok = rgba_u8(42, 203, 128, 1.0);
    }
    return t;
}

static void cairo_set_vf_rgba(cairo_t *cr, VfRgba c) {
    cairo_set_source_rgba(cr, c.r, c.g, c.b, c.a);
}

static void cairo_rounded_rect_path(cairo_t *cr, double x, double y, double w, double h, double r) {
    double max_r = (w < h ? w : h) * 0.5;
    if (r > max_r) {
        r = max_r;
    }
    if (r < 0.0) {
        r = 0.0;
    }
    cairo_new_sub_path(cr);
    cairo_arc(cr, x + w - r, y + r, r, -M_PI / 2.0, 0.0);
    cairo_arc(cr, x + w - r, y + h - r, r, 0.0, M_PI / 2.0);
    cairo_arc(cr, x + r, y + h - r, r, M_PI / 2.0, M_PI);
    cairo_arc(cr, x + r, y + r, r, M_PI, 1.5 * M_PI);
    cairo_close_path(cr);
}

static void draw_lock_glyph(cairo_t *cr, double x, double y, VfRgba color) {
    cairo_save(cr);
    cairo_set_vf_rgba(cr, color);
    cairo_set_line_width(cr, 1.3);
    cairo_rounded_rect_path(cr, x, y + 4.5, 8.0, 6.5, 1.5);
    cairo_fill(cr);
    cairo_new_sub_path(cr);
    cairo_arc(cr, x + 4.0, y + 4.5, 2.3, M_PI, 2.0 * M_PI);
    cairo_stroke(cr);
    cairo_restore(cr);
}

static void draw_signal_glyph(cairo_t *cr, double cx, double cy, uint32_t signal_tag, VfThemeTokens t) {
    cairo_save(cr);
    if (signal_tag == VF_SIGNAL_LATCHED_AMBER) {
        cairo_set_vf_rgba(cr, t.signal_locked);
        cairo_rounded_rect_path(cr, cx - 4.0, cy - 4.0, 8.0, 8.0, 2.0);
        cairo_fill(cr);
    } else if (signal_tag == VF_SIGNAL_POLISH_CERULEAN) {
        cairo_set_vf_rgba(cr, t.signal_polish);
        cairo_set_line_width(cr, 1.8);
        cairo_arc(cr, cx, cy, 4.0, 0.0, 1.65 * M_PI);
        cairo_stroke(cr);
    } else if (signal_tag == VF_SIGNAL_READY_JADE) {
        cairo_set_vf_rgba(cr, t.signal_ok);
        cairo_arc(cr, cx, cy, 4.0, 0.0, 2.0 * M_PI);
        cairo_fill(cr);
    } else if (signal_tag == VF_SIGNAL_ALERT_AMBER) {
        cairo_set_vf_rgba(cr, t.signal_locked);
        cairo_move_to(cr, cx, cy - 4.5);
        cairo_line_to(cr, cx + 4.5, cy + 4.0);
        cairo_line_to(cr, cx - 4.5, cy + 4.0);
        cairo_close_path(cr);
        cairo_fill(cr);
    } else {
        cairo_set_vf_rgba(cr, t.signal_rec_soft);
        cairo_arc(cr, cx, cy, 7.0, 0.0, 2.0 * M_PI);
        cairo_fill(cr);
        cairo_set_vf_rgba(cr, t.signal_rec);
        cairo_arc(cr, cx, cy, 4.0, 0.0, 2.0 * M_PI);
        cairo_fill(cr);
    }
    cairo_restore(cr);
}

static void draw_pango_text(
    cairo_t *cr,
    const char *text,
    const char *font_desc_str,
    bool tabular_nums,
    VfRgba color,
    double x,
    double y,
    int max_width_px,
    int max_lines
) {
    if (!text || text[0] == '\0') {
        return;
    }
    PangoLayout *layout = pango_cairo_create_layout(cr);
    PangoFontDescription *desc = pango_font_description_from_string(font_desc_str);
    pango_layout_set_font_description(layout, desc);
    pango_font_description_free(desc);

    pango_layout_set_auto_dir(layout, TRUE);
    pango_layout_set_text(layout, text, -1);

    if (tabular_nums) {
        PangoAttrList *attrs = pango_attr_list_new();
        PangoAttribute *tnum = pango_attr_font_features_new("tnum=1");
        pango_attr_list_insert(attrs, tnum);
        pango_layout_set_attributes(layout, attrs);
        pango_attr_list_unref(attrs);
    }

    if (max_width_px > 0) {
        pango_layout_set_width(layout, max_width_px * PANGO_SCALE);
        pango_layout_set_wrap(layout, PANGO_WRAP_WORD_CHAR);
    }
    if (max_lines > 0) {
        pango_layout_set_height(layout, -max_lines);
        pango_layout_set_ellipsize(layout, PANGO_ELLIPSIZE_END);
    }

    int tw = 0;
    int th = 0;
    pango_layout_get_pixel_size(layout, &tw, &th);
    (void)tw;

    cairo_save(cr);
    cairo_set_vf_rgba(cr, color);
    cairo_move_to(cr, x, y - (max_lines == 1 ? (double)th * 0.5 : 0.0));
    pango_cairo_show_layout(cr, layout);
    cairo_restore(cr);

    g_object_unref(layout);
}

static void render_capsule_cairo(cairo_t *cr, int alloc_w, int alloc_h) {
    if (alloc_w <= 0 || alloc_h <= 0) {
        return;
    }

    double w = (double)alloc_w;
    double h = (double)alloc_h;
    const VfHudSnapshot *snap = &g_desktop.snapshot;
    VfThemeTokens tokens = select_tokens(
        g_desktop.light_theme,
        g_desktop.reduced_transparency,
        g_desktop.high_contrast
    );

    cairo_save(cr);
    cairo_set_operator(cr, CAIRO_OPERATOR_SOURCE);
    cairo_set_source_rgba(cr, 0.0, 0.0, 0.0, 0.0);
    cairo_paint(cr);
    cairo_restore(cr);

    double radius = snap->corner_radius_pt > 0 ? (double)snap->corner_radius_pt : 20.0;
    cairo_rounded_rect_path(cr, 0.5, 0.5, w - 1.0, h - 1.0, radius);
    cairo_set_vf_rgba(cr, tokens.surface_hud);
    cairo_fill_preserve(cr);
    cairo_set_line_width(cr, 1.0);
    cairo_set_vf_rgba(cr, tokens.border_hairline);
    cairo_stroke(cr);

    cairo_save(cr);
    cairo_rounded_rect_path(cr, 1.0, 1.0, w - 2.0, h - 2.0, radius - 0.5);
    cairo_clip(cr);
    cairo_set_vf_rgba(cr, tokens.border_specular);
    cairo_set_line_width(cr, 1.0);
    cairo_move_to(cr, radius * 0.6, 1.5);
    cairo_line_to(cr, w - radius * 0.6, 1.5);
    cairo_stroke(cr);
    cairo_restore(cr);

    bool is_expanded = (snap->geometry_tag == VF_HUD_GHOST_380X88) || (h >= 70.0);
    double header_cy = is_expanded ? 20.0 : (h * 0.5);

    draw_signal_glyph(cr, 18.0, header_cy, snap->signal_tag, tokens);

    double cursor_x = 30.0;
    if (snap->secure_lock) {
        draw_lock_glyph(cr, cursor_x, header_cy - 5.5, tokens.signal_locked);
        cursor_x += 12.0;
    }

    draw_pango_text(
        cr,
        snap->badge_label,
        "Inter, Cantarell, Noto Sans CJK SC, Sans 8.5",
        false,
        tokens.ink_secondary,
        cursor_x,
        header_cy,
        56,
        1
    );

    double bars_start_x = is_expanded ? (w * 0.5 - 24.0) : (cursor_x + 40.0);
    VfRgba bar_active = tokens.ink_primary;
    if (snap->signal_tag == VF_SIGNAL_POLISH_CERULEAN) {
        bar_active = tokens.signal_polish;
    } else if (snap->signal_tag == VF_SIGNAL_LATCHED_AMBER) {
        bar_active = tokens.signal_locked;
    } else if (snap->signal_tag == VF_SIGNAL_REC_VERMILION) {
        bar_active = tokens.signal_rec;
    }

    for (int i = 0; i < 9; ++i) {
        float level = snap->bars[i];
        if (!isfinite(level) || level < 0.0f) {
            level = 0.0f;
        }
        if (level > 1.0f) {
            level = 1.0f;
        }
        double bar_h = 4.0 + (double)level * 16.0;
        double bx = bars_start_x + (double)i * 5.2;
        double by = header_cy - bar_h * 0.5;
        VfRgba c = (i == 4 && level > 0.25f) ? bar_active : tokens.ink_primary;
        c.a = 0.42 + 0.58 * (double)level;
        cairo_set_vf_rgba(cr, c);
        cairo_rounded_rect_path(cr, bx, by, 2.8, bar_h, 1.4);
        cairo_fill(cr);
    }

    draw_pango_text(
        cr,
        snap->elapsed_label,
        "Inter, Cantarell, Sans 8.5",
        true,
        tokens.ink_secondary,
        w - 38.0,
        header_cy,
        34,
        1
    );

    if (is_expanded && snap->ghost_utf8[0] != '\0') {
        double text_x = 14.0;
        double text_y = 36.0;
        int text_max_w = (int)(w - 28.0);
        VfRgba ghost_color = (snap->state_tag == VF_STATE_NOTICE) ? tokens.ink_primary : tokens.ink_ghost;
        if (snap->signal_tag == VF_SIGNAL_REC_VERMILION || snap->signal_tag == VF_SIGNAL_LATCHED_AMBER) {
            ghost_color = tokens.ink_primary;
            ghost_color.a = 0.88;
        }

        if (snap->ghost_has_top_fade) {
            cairo_push_group(cr);
            draw_pango_text(
                cr,
                snap->ghost_utf8,
                "Inter, Cantarell, Noto Sans CJK SC, Sans 10.5",
                false,
                ghost_color,
                text_x,
                text_y,
                text_max_w,
                2
            );
            cairo_pattern_t * content = cairo_pop_group(cr);
            cairo_pattern_t *mask = cairo_pattern_create_linear(0.0, text_y, 0.0, text_y + 18.0);
            cairo_pattern_add_color_stop_rgba(mask, 0.0, 0.0, 0.0, 0.0, 0.18);
            cairo_pattern_add_color_stop_rgba(mask, 1.0, 0.0, 0.0, 0.0, 1.0);
            cairo_save(cr);
            cairo_set_source(cr, content);
            cairo_mask(cr, mask);
            cairo_restore(cr);
            cairo_pattern_destroy(mask);
            cairo_pattern_destroy(content);
        } else {
            draw_pango_text(
                cr,
                snap->ghost_utf8,
                "Inter, Cantarell, Noto Sans CJK SC, Sans 10.5",
                false,
                ghost_color,
                text_x,
                text_y,
                text_max_w,
                2
            );
        }
    }
}

static gboolean on_capsule_draw(GtkWidget *widget, cairo_t *cr, gpointer user_data) {
    (void)user_data;
    int alloc_w = gtk_widget_get_allocated_width(widget);
    int alloc_h = gtk_widget_get_allocated_height(widget);
    if (alloc_w <= 0 || alloc_h <= 0) {
        return FALSE;
    }
    render_capsule_cairo(cr, alloc_w, alloc_h);
    return TRUE;
}

static void apply_x11_non_activating_attributes(GtkWidget *win) {
    GdkWindow *gdk_win = gtk_widget_get_window(win);
    if (!gdk_win || !GDK_IS_X11_WINDOW(gdk_win)) {
        return;
    }
    GdkDisplay *gdk_dpy = gdk_window_get_display(gdk_win);
    Display *dpy = GDK_DISPLAY_XDISPLAY(gdk_dpy);
    Window xid = GDK_WINDOW_XID(gdk_win);

    gdk_window_set_override_redirect(gdk_win, TRUE);
    XSetWindowAttributes swa;
    swa.override_redirect = True;
    XChangeWindowAttributes(dpy, xid, CWOverrideRedirect, &swa);

    Atom wm_type = XInternAtom(dpy, "_NET_WM_WINDOW_TYPE", False);
    Atom wm_type_notif = XInternAtom(dpy, "_NET_WM_WINDOW_TYPE_NOTIFICATION", False);
    XChangeProperty(
        dpy,
        xid,
        wm_type,
        XA_ATOM,
        32,
        PropModeReplace,
        (const unsigned char *)&wm_type_notif,
        1
    );

    Atom wm_state = XInternAtom(dpy, "_NET_WM_STATE", False);
    Atom states[3];
    states[0] = XInternAtom(dpy, "_NET_WM_STATE_ABOVE", False);
    states[1] = XInternAtom(dpy, "_NET_WM_STATE_SKIP_TASKBAR", False);
    states[2] = XInternAtom(dpy, "_NET_WM_STATE_SKIP_PAGER", False);
    XChangeProperty(
        dpy,
        xid,
        wm_state,
        XA_ATOM,
        32,
        PropModeReplace,
        (const unsigned char *)states,
        3
    );

    XserverRegion empty_region = XFixesCreateRegion(dpy, NULL, 0);
    XFixesSetWindowShapeRegion(dpy, xid, ShapeInput, 0, 0, empty_region);
    XFixesDestroyRegion(dpy, empty_region);
    XFlush(dpy);
}

static void position_x11_capsule(GtkWindow *win, uint16_t w, uint16_t h) {
    GdkDisplay *display = gdk_display_get_default();
    if (!display) {
        return;
    }
    GdkMonitor *mon = gdk_display_get_primary_monitor(display);
    if (!mon && gdk_display_get_n_monitors(display) > 0) {
        mon = gdk_display_get_monitor(display, 0);
    }
    GdkRectangle area = {0, 0, 1280, 720};
    if (mon) {
        gdk_monitor_get_workarea(mon, &area);
        if (area.width <= 0 || area.height <= 0) {
            gdk_monitor_get_geometry(mon, &area);
        }
    }
    int x = area.x + (area.width - (int)w) / 2;
    int y = area.y + area.height - (int)h - 36;
    if (y < area.y) {
        y = area.y;
    }
    gtk_window_move(win, x, y);

    GtkWidget *widget = GTK_WIDGET(win);
    GdkWindow *gdk_win = gtk_widget_get_window(widget);
    if (gdk_win && GDK_IS_X11_WINDOW(gdk_win)) {
        Display *dpy = GDK_DISPLAY_XDISPLAY(display);
        Window xid = GDK_WINDOW_XID(gdk_win);
        XMoveResizeWindow(dpy, xid, x, y, (unsigned int)w, (unsigned int)h);
        XFlush(dpy);
    }
}

static void on_window_realize(GtkWidget *widget, gpointer user_data) {
    (void)user_data;
    if (g_desktop.backend_tag == VF_LINUX_HUD_X11_OVERRIDE_REDIRECT) {
        apply_x11_non_activating_attributes(widget);
    }
}

static void push_tray_action(uint32_t action_tag) {
    if (action_tag == VF_LINUX_TRAY_ACTION_NONE) {
        return;
    }
    if (g_desktop.tray_action_count >= 32u) {
        g_desktop.tray_action_head = (g_desktop.tray_action_head + 1u) % 32u;
        g_desktop.tray_action_count -= 1u;
    }
    size_t slot = (g_desktop.tray_action_head + g_desktop.tray_action_count) % 32u;
    g_desktop.tray_actions[slot] = action_tag;
    g_desktop.tray_action_count += 1u;
}

static bool ensure_tray_gtk_ready(void) {
    if (!g_desktop.gtk_ready) {
        const char *wl = getenv("WAYLAND_DISPLAY");
        const char *x11 = getenv("DISPLAY");
        if ((!wl || wl[0] == '\0') && (!x11 || x11[0] == '\0')) {
            return false;
        }
        int argc = 0;
        char **argv = NULL;
        if (!gtk_init_check(&argc, &argv)) {
            return false;
        }
        g_desktop.gtk_ready = true;
    }
    return gdk_display_get_default() != NULL;
}

static const char *qwen_mode_short_label(uint32_t tag) {
    switch (tag) {
        case VF_QWEN_MODE_FORCE_ON:
            return "Force On";
        case VF_QWEN_MODE_OFF_DETERMINISTIC:
            return "Off Rule-Only";
        case VF_QWEN_MODE_BYPASS_RAW:
            return "Bypass Raw";
        default:
            return "Auto";
    }
}

static const char *asr_model_short_label(uint32_t tag) {
    switch (tag) {
        case VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8:
            return "SenseVoice-INT8";
        case VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL:
            return "Zipformer-Bi";
        case VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8:
            return "Qwen3-ASR-0.6B";
        case VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8:
            return "Qwen3-ASR-1.7B";
        default:
            return "Auto";
    }
}

static const char *qwen_backend_short_label(uint32_t tag) {
    switch (tag) {
        case VF_QWEN_BACKEND_NCNN_INT8:
            return "0.6B";
        case VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8:
            return "3.5-2B";
        case VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8:
            return "3.5-4B";
        default:
            return "Auto";
    }
}

static const char *polish_tier_short_label(uint32_t tag) {
    switch (tag) {
        case VF_POLISH_TIER_3_SLM:
            return "T3-Qwen";
        case VF_POLISH_TIER_2_EDIT_TAGGER:
            return "T2-Edit";
        case VF_POLISH_TIER_1_DETERMINISTIC:
            return "T1-Fast";
        default:
            return "Raw";
    }
}

static const char *bean_phase_short_label(uint32_t tag) {
    switch (tag) {
        case VF_BEAN_PHASE_SCANNING:
            return "Scanning";
        case VF_BEAN_PHASE_CONNECTING:
            return "Connecting";
        case VF_BEAN_PHASE_HANDSHAKING:
            return "Handshaking";
        case VF_BEAN_PHASE_AWAITING_CASE_BUTTON:
            return "AwaitingCaseButton";
        case VF_BEAN_PHASE_AUTH_LOCKED:
            return "AuthLocked";
        case VF_BEAN_PHASE_READY_IDLE:
            return "ReadyIdle";
        case VF_BEAN_PHASE_STARTING_STREAM:
            return "StartingStream";
        case VF_BEAN_PHASE_STREAMING_LIVE:
            return "StreamingLive";
        case VF_BEAN_PHASE_DRAINING_TAIL:
            return "DrainingTail";
        default:
            return "Unpaired";
    }
}

static const char *capture_source_short_label(uint32_t tag) {
    switch (tag) {
        case 1u:
            return "Anker Bean";
        case 2u:
            return "Replay WAV";
        default:
            return "Local Mic";
    }
}

enum {
    VF_DBG_COL_ID_U64 = 0,
    VF_DBG_COL_ID_STR,
    VF_DBG_COL_SOURCE,
    VF_DBG_COL_PIPELINE,
    VF_DBG_COL_DURATION,
    VF_DBG_COL_RMS,
    VF_DBG_COL_LATENCY,
    VF_DBG_COL_RAW_PREVIEW,
    VF_DBG_COL_POLISHED_PREVIEW,
    VF_DBG_COL_RAW_FULL,
    VF_DBG_COL_POLISHED_FULL,
    VF_DBG_COL_WAV_PATH,
    VF_DBG_COL_APP_PROFILE,
    VF_DBG_NUM_COLS
};

static PangoAttrList *create_tabular_monospace_attrs(void) {
    PangoAttrList *attrs = pango_attr_list_new();
    pango_attr_list_insert(attrs, pango_attr_family_new("Monospace"));
    pango_attr_list_insert(attrs, pango_attr_font_features_new("tnum=1"));
    return attrs;
}

static void apply_label_tabular_monospace(GtkWidget *label) {
    PangoAttrList *attrs = create_tabular_monospace_attrs();
    gtk_label_set_attributes(GTK_LABEL(label), attrs);
    pango_attr_list_unref(attrs);
}

static void apply_label_bold(GtkWidget *label) {
    PangoAttrList *attrs = pango_attr_list_new();
    pango_attr_list_insert(attrs, pango_attr_weight_new(PANGO_WEIGHT_SEMIBOLD));
    gtk_label_set_attributes(GTK_LABEL(label), attrs);
    pango_attr_list_unref(attrs);
}

static void sanitize_single_line_preview(char *dst, size_t cap, const char *src) {
    if (cap == 0) {
        return;
    }
    if (!src || src[0] == '\0') {
        snprintf(dst, cap, "%s", "(empty)");
        return;
    }
    size_t j = 0;
    for (size_t i = 0; src[i] != '\0' && j + 1u < cap; ++i) {
        char c = src[i];
        if (c == '\n' || c == '\r' || c == '\t') {
            if (j > 0 && dst[j - 1u] != ' ') {
                dst[j++] = ' ';
            }
        } else {
            dst[j++] = c;
        }
    }
    dst[j] = '\0';
}

static int asr_tag_to_combo_idx(uint32_t tag) {
    switch (tag) {
        case VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8:
            return 1;
        case VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL:
            return 2;
        case VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8:
            return 3;
        case VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8:
            return 4;
        default:
            return 0;
    }
}

static int qwen_tag_to_combo_idx(uint32_t tag) {
    switch (tag) {
        case VF_QWEN_MODE_FORCE_ON:
            return 1;
        case VF_QWEN_MODE_OFF_DETERMINISTIC:
            return 2;
        case VF_QWEN_MODE_BYPASS_RAW:
            return 3;
        default:
            return 0;
    }
}

static int qwen_backend_tag_to_combo_idx(uint32_t tag) {
    switch (tag) {
        case VF_QWEN_BACKEND_NCNN_INT8:
            return 1;
        case VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8:
            return 2;
        case VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8:
            return 3;
        default:
            return 0;
    }
}

static bool qwen_mode_is_enabled_toggle(uint32_t tag) {
    return tag == VF_QWEN_MODE_AUTO || tag == VF_QWEN_MODE_FORCE_ON;
}

static void on_debug_asr_combo_changed(GtkComboBox *combo, gpointer user_data) {
    (void)user_data;
    if (g_desktop.debug_suppress_cb) {
        return;
    }
    gint idx = gtk_combo_box_get_active(combo);
    if (idx == 1) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_ASR_SENSE_VOICE);
    } else if (idx == 2) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_ASR_ZIPFORMER);
    } else if (idx == 3) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_0_6B);
    } else if (idx == 4) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_1_7B);
    } else if (idx == 0) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_ASR_AUTO);
    }
}

static void on_debug_qwen_switch_active_notify(GObject *obj, GParamSpec *pspec, gpointer user_data) {
    (void)pspec;
    (void)user_data;
    if (g_desktop.debug_suppress_cb) {
        return;
    }
    gboolean enabled = gtk_switch_get_active(GTK_SWITCH(obj));
    push_tray_action(
        enabled ? VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON : VF_LINUX_TRAY_ACTION_SET_QWEN_OFF
    );
}

static void on_debug_qwen_combo_changed(GtkComboBox *combo, gpointer user_data) {
    (void)user_data;
    if (g_desktop.debug_suppress_cb) {
        return;
    }
    gint idx = gtk_combo_box_get_active(combo);
    if (idx == 1) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON);
    } else if (idx == 2) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_OFF);
    } else if (idx == 3) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_BYPASS);
    } else if (idx == 0) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_AUTO);
    }
}

static void on_debug_qwen_backend_combo_changed(GtkComboBox *combo, gpointer user_data) {
    (void)user_data;
    if (g_desktop.debug_suppress_cb) {
        return;
    }
    gint idx = gtk_combo_box_get_active(combo);
    if (idx == 1) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_0_6B);
    } else if (idx == 2) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_2B);
    } else if (idx == 3) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_4B);
    } else if (idx == 0) {
        push_tray_action(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_AUTO);
    }
}

enum {
    VF_EVAL_COL_PIPELINE = 0,
    VF_EVAL_COL_WEIGHT,
    VF_EVAL_COL_LATENCY,
    VF_EVAL_COL_ACCURACY,
    VF_EVAL_COL_ZERO_EDIT,
    VF_EVAL_COL_TRANSCRIPT,
    VF_EVAL_NUM_COLS
};

static const VfLinuxDebugUtteranceRow *find_debug_row_by_id(uint64_t utterance_id) {
    if (utterance_id == 0) {
        return NULL;
    }
    for (size_t i = 0; i < g_desktop.debug_row_count; ++i) {
        if (g_desktop.debug_rows[i].utterance_id == utterance_id) {
            return &g_desktop.debug_rows[i];
        }
    }
    return NULL;
}

static void format_eval_weight_cell(char *dst, size_t cap, bool is_cloud, uint64_t weight_bytes) {
    if (is_cloud) {
        snprintf(dst, cap, "%s", "Cloud Rail");
    } else if (weight_bytes >= 1073741824ULL) {
        snprintf(dst, cap, "%.2f GiB", (double)weight_bytes / 1073741824.0);
    } else if (weight_bytes > 0) {
        snprintf(dst, cap, "%.0f MB", (double)weight_bytes / 1048576.0);
    } else {
        snprintf(dst, cap, "%s", "0 MB");
    }
}

static void populate_selected_utterance_eval_widgets(const VfLinuxDebugUtteranceRow *row, bool force_reload_entries) {
    if (g_desktop.debug_eval_list_store) {
        gtk_list_store_clear(g_desktop.debug_eval_list_store);
        if (row) {
            uint32_t count = row->eval_cell_count;
            if (count > VF_LINUX_DEBUG_MAX_EVAL_CELLS) {
                count = VF_LINUX_DEBUG_MAX_EVAL_CELLS;
            }
            for (uint32_t i = 0; i < count; ++i) {
                const VfLinuxDebugEvalCell *cell = &row->eval_cells[i];
                char weight_buf[32];
                char lat_buf[32];
                char acc_buf[32];
                char zero_buf[16];
                char tx_prev[256];

                format_eval_weight_cell(
                    weight_buf,
                    sizeof(weight_buf),
                    cell->is_cloud_reference,
                    cell->total_weight_bytes
                );
                double lat = isfinite(cell->total_latency_ms) && cell->total_latency_ms >= 0.0
                    ? cell->total_latency_ms
                    : 0.0;
                snprintf(lat_buf, sizeof(lat_buf), "%.1f ms", lat);
                if (cell->has_metrics) {
                    double acc = isfinite(cell->accuracy_pct) ? cell->accuracy_pct : 0.0;
                    snprintf(acc_buf, sizeof(acc_buf), "%.1f%%", acc);
                    snprintf(zero_buf, sizeof(zero_buf), "%s", cell->zero_edit ? "YES" : "NO");
                } else {
                    snprintf(acc_buf, sizeof(acc_buf), "%s", "n/a");
                    snprintf(zero_buf, sizeof(zero_buf), "%s", "n/a");
                }
                sanitize_single_line_preview(tx_prev, sizeof(tx_prev), cell->transcript_utf8);

                GtkTreeIter iter;
                gtk_list_store_append(g_desktop.debug_eval_list_store, &iter);
                gtk_list_store_set(
                    g_desktop.debug_eval_list_store,
                    &iter,
                    VF_EVAL_COL_PIPELINE, cell->pipeline_utf8,
                    VF_EVAL_COL_WEIGHT, weight_buf,
                    VF_EVAL_COL_LATENCY, lat_buf,
                    VF_EVAL_COL_ACCURACY, acc_buf,
                    VF_EVAL_COL_ZERO_EDIT, zero_buf,
                    VF_EVAL_COL_TRANSCRIPT, tx_prev,
                    -1
                );
            }
        }
    }

    if (row) {
        bool switched_utterance = (g_desktop.debug_loaded_entry_id != row->utterance_id);
        if (switched_utterance || force_reload_entries) {
            g_desktop.debug_loaded_entry_id = row->utterance_id;
            if (g_desktop.debug_expected_entry &&
                (!gtk_widget_has_focus(g_desktop.debug_expected_entry) || switched_utterance)) {
                const char *seed_exp = row->expected_utf8[0] != '\0'
                    ? row->expected_utf8
                    : row->polished_utf8;
                gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_expected_entry), seed_exp);
            }
            if (g_desktop.debug_error_tags_entry &&
                (!gtk_widget_has_focus(g_desktop.debug_error_tags_entry) || switched_utterance)) {
                gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_error_tags_entry), row->error_tags_utf8);
            }
        }
        const char *chart_candidate = row->chart_html_path_utf8[0] != '\0'
            ? row->chart_html_path_utf8
            : g_desktop.debug_state.default_chart_html_utf8;
        snprintf(
            g_desktop.debug_selected_chart_html_path,
            sizeof(g_desktop.debug_selected_chart_html_path),
            "%s",
            chart_candidate
        );
    } else {
        g_desktop.debug_loaded_entry_id = 0;
        snprintf(
            g_desktop.debug_selected_chart_html_path,
            sizeof(g_desktop.debug_selected_chart_html_path),
            "%s",
            g_desktop.debug_state.default_chart_html_utf8
        );
    }

    bool has_row = (row != NULL);
    if (g_desktop.debug_run_eval_btn) {
        gtk_widget_set_sensitive(
            g_desktop.debug_run_eval_btn,
            (has_row && !g_desktop.debug_state.eval_busy) ? TRUE : FALSE
        );
    }
    if (g_desktop.debug_save_case_btn) {
        gtk_widget_set_sensitive(
            g_desktop.debug_save_case_btn,
            (has_row && !g_desktop.debug_state.feedback_busy) ? TRUE : FALSE
        );
    }
    if (g_desktop.debug_upload_hf_btn) {
        gtk_widget_set_sensitive(
            g_desktop.debug_upload_hf_btn,
            (has_row && !g_desktop.debug_state.feedback_busy) ? TRUE : FALSE
        );
    }
    if (g_desktop.debug_open_chart_btn) {
        bool chart_ready = (g_desktop.debug_selected_chart_html_path[0] != '\0' &&
                            access(g_desktop.debug_selected_chart_html_path, R_OK) == 0);
        gtk_widget_set_sensitive(g_desktop.debug_open_chart_btn, chart_ready ? TRUE : FALSE);
    }
    if (g_desktop.debug_workbench_status_label) {
        if (g_desktop.debug_state.workbench_status_utf8[0] != '\0') {
            gtk_label_set_text(
                GTK_LABEL(g_desktop.debug_workbench_status_label),
                g_desktop.debug_state.workbench_status_utf8
            );
        } else if (row && (row->hf_dataset_url_utf8[0] != '\0' || row->saved_case_dir_utf8[0] != '\0')) {
            char fb_buf[768];
            if (row->hf_dataset_url_utf8[0] != '\0' && row->saved_case_dir_utf8[0] != '\0') {
                snprintf(
                    fb_buf,
                    sizeof(fb_buf),
                    "Saved: %.320s | HF Vault: %.360s",
                    row->saved_case_dir_utf8,
                    row->hf_dataset_url_utf8
                );
            } else if (row->hf_dataset_url_utf8[0] != '\0') {
                snprintf(fb_buf, sizeof(fb_buf), "HF Vault: %.680s", row->hf_dataset_url_utf8);
            } else {
                snprintf(fb_buf, sizeof(fb_buf), "Saved Eval Case: %.680s", row->saved_case_dir_utf8);
            }
            gtk_label_set_text(GTK_LABEL(g_desktop.debug_workbench_status_label), fb_buf);
        } else {
            gtk_label_set_text(
                GTK_LABEL(g_desktop.debug_workbench_status_label),
                "Password Shield fields record 0 WAVs and 0 transcripts (ring cap 20)."
            );
        }
    }
}

static void push_inspector_command(uint32_t cmd_tag) {
    if (cmd_tag == VF_LINUX_INSPECTOR_CMD_NONE) {
        return;
    }
    VfLinuxDebugInspectorCommand cmd;
    memset(&cmd, 0, sizeof(cmd));
    cmd.cmd_tag = cmd_tag;
    cmd.utterance_id = g_desktop.debug_selected_id;
    cmd.include_app_context = g_desktop.debug_include_ctx_check &&
        gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(g_desktop.debug_include_ctx_check));

    if (g_desktop.debug_expected_entry) {
        const gchar *txt = gtk_entry_get_text(GTK_ENTRY(g_desktop.debug_expected_entry));
        snprintf(cmd.expected_utf8, sizeof(cmd.expected_utf8), "%s", txt ? txt : "");
    }
    if (g_desktop.debug_magpie_url_entry) {
        const gchar *txt = gtk_entry_get_text(GTK_ENTRY(g_desktop.debug_magpie_url_entry));
        snprintf(cmd.magpie_url_utf8, sizeof(cmd.magpie_url_utf8), "%s", txt ? txt : "");
    }
    if (g_desktop.debug_magpie_models_entry) {
        const gchar *txt = gtk_entry_get_text(GTK_ENTRY(g_desktop.debug_magpie_models_entry));
        snprintf(cmd.magpie_models_utf8, sizeof(cmd.magpie_models_utf8), "%s", txt ? txt : "");
    }
    if (g_desktop.debug_error_tags_entry) {
        const gchar *txt = gtk_entry_get_text(GTK_ENTRY(g_desktop.debug_error_tags_entry));
        snprintf(cmd.error_tags_utf8, sizeof(cmd.error_tags_utf8), "%s", txt ? txt : "");
    }
    if (g_desktop.debug_hf_repo_entry) {
        const gchar *txt = gtk_entry_get_text(GTK_ENTRY(g_desktop.debug_hf_repo_entry));
        snprintf(cmd.hf_repo_utf8, sizeof(cmd.hf_repo_utf8), "%s", txt ? txt : "");
    }

    if (g_desktop.inspector_cmd_count >= 16u) {
        g_desktop.inspector_cmd_head = (g_desktop.inspector_cmd_head + 1u) % 16u;
        g_desktop.inspector_cmd_count -= 1u;
    }
    size_t slot = (g_desktop.inspector_cmd_head + g_desktop.inspector_cmd_count) % 16u;
    g_desktop.inspector_cmds[slot] = cmd;
    g_desktop.inspector_cmd_count += 1u;
}

static void on_debug_download_bundle_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    uint32_t tag = (uint32_t)GPOINTER_TO_UINT(user_data);
    push_tray_action(tag);
}

static void on_debug_run_eval_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    (void)user_data;
    if (g_desktop.debug_selected_id == 0) {
        return;
    }
    push_inspector_command(VF_LINUX_INSPECTOR_CMD_RUN_EVAL);
}

static void on_debug_open_pareto_chart_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    (void)user_data;
    if (g_desktop.debug_selected_chart_html_path[0] == '\0' ||
        access(g_desktop.debug_selected_chart_html_path, R_OK) != 0) {
        return;
    }
    gchar *opener = g_find_program_in_path("xdg-open");
    if (!opener) {
        return;
    }
    gchar *argv[3];
    argv[0] = opener;
    argv[1] = g_desktop.debug_selected_chart_html_path;
    argv[2] = NULL;
    (void)g_spawn_async(
        NULL,
        argv,
        NULL,
        (GSpawnFlags)(G_SPAWN_STDOUT_TO_DEV_NULL | G_SPAWN_STDERR_TO_DEV_NULL),
        NULL,
        NULL,
        NULL,
        NULL
    );
    g_free(opener);
}

static void on_debug_error_tag_combo_changed(GtkComboBox *combo, gpointer user_data) {
    (void)user_data;
    if (g_desktop.debug_suppress_cb || !g_desktop.debug_error_tags_entry) {
        return;
    }
    const gchar *tag_id = gtk_combo_box_get_active_id(combo);
    if (!tag_id || strcmp(tag_id, "none") == 0) {
        return;
    }
    const gchar *cur = gtk_entry_get_text(GTK_ENTRY(g_desktop.debug_error_tags_entry));
    if (!cur || cur[0] == '\0') {
        gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_error_tags_entry), tag_id);
    } else if (!str_contains_ascii_ci(cur, tag_id)) {
        char merged[VF_LINUX_DEBUG_APP_CAP];
        snprintf(merged, sizeof(merged), "%s, %s", cur, tag_id);
        gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_error_tags_entry), merged);
    }
    g_desktop.debug_suppress_cb = true;
    gtk_combo_box_set_active(combo, 0);
    g_desktop.debug_suppress_cb = false;
}

static void on_debug_save_case_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    (void)user_data;
    if (g_desktop.debug_selected_id == 0) {
        return;
    }
    push_inspector_command(VF_LINUX_INSPECTOR_CMD_SAVE_FEEDBACK);
}

static void on_debug_upload_hf_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    (void)user_data;
    if (g_desktop.debug_selected_id == 0) {
        return;
    }
    push_inspector_command(VF_LINUX_INSPECTOR_CMD_UPLOAD_HF);
}

static void on_debug_tree_selection_changed(GtkTreeSelection *selection, gpointer user_data) {
    (void)user_data;
    GtkTreeModel *model = NULL;
    GtkTreeIter iter;
    if (gtk_tree_selection_get_selected(selection, &model, &iter)) {
        guint64 id_val = 0;
        gchar *raw_full = NULL;
        gchar *polished_full = NULL;
        gchar *wav_path = NULL;
        gchar *app_prof = NULL;
        gtk_tree_model_get(
            model,
            &iter,
            VF_DBG_COL_ID_U64, &id_val,
            VF_DBG_COL_RAW_FULL, &raw_full,
            VF_DBG_COL_POLISHED_FULL, &polished_full,
            VF_DBG_COL_WAV_PATH, &wav_path,
            VF_DBG_COL_APP_PROFILE, &app_prof,
            -1
        );
        g_desktop.debug_selected_id = (uint64_t)id_val;
        snprintf(
            g_desktop.debug_selected_wav_path,
            sizeof(g_desktop.debug_selected_wav_path),
            "%s",
            wav_path ? wav_path : ""
        );
        char meta_buf[768];
        snprintf(
            meta_buf,
            sizeof(meta_buf),
            "Context: %.120s   |   WAV: %.520s",
            (app_prof && app_prof[0] != '\0') ? app_prof : "unknown",
            (wav_path && wav_path[0] != '\0') ? wav_path : "none"
        );
        if (g_desktop.debug_detail_meta_label) {
            gtk_label_set_text(GTK_LABEL(g_desktop.debug_detail_meta_label), meta_buf);
        }
        if (g_desktop.debug_detail_raw_label) {
            gtk_label_set_text(
                GTK_LABEL(g_desktop.debug_detail_raw_label),
                (raw_full && raw_full[0] != '\0') ? raw_full : "(empty)"
            );
        }
        if (g_desktop.debug_detail_polished_label) {
            gtk_label_set_text(
                GTK_LABEL(g_desktop.debug_detail_polished_label),
                (polished_full && polished_full[0] != '\0') ? polished_full : "(empty)"
            );
        }
        if (g_desktop.debug_play_btn) {
            bool can_play = (wav_path && wav_path[0] != '\0' && access(wav_path, R_OK) == 0);
            gtk_widget_set_sensitive(g_desktop.debug_play_btn, can_play ? TRUE : FALSE);
        }
        populate_selected_utterance_eval_widgets(find_debug_row_by_id(g_desktop.debug_selected_id), false);
        g_free(raw_full);
        g_free(polished_full);
        g_free(wav_path);
        g_free(app_prof);
    } else {
        g_desktop.debug_selected_id = 0;
        g_desktop.debug_selected_wav_path[0] = '\0';
        if (g_desktop.debug_detail_meta_label) {
            gtk_label_set_text(
                GTK_LABEL(g_desktop.debug_detail_meta_label),
                "Select a non-secure utterance above to inspect transcripts and WAV audio."
            );
        }
        if (g_desktop.debug_detail_raw_label) {
            gtk_label_set_text(GTK_LABEL(g_desktop.debug_detail_raw_label), "-");
        }
        if (g_desktop.debug_detail_polished_label) {
            gtk_label_set_text(GTK_LABEL(g_desktop.debug_detail_polished_label), "-");
        }
        if (g_desktop.debug_play_btn) {
            gtk_widget_set_sensitive(g_desktop.debug_play_btn, FALSE);
        }
        populate_selected_utterance_eval_widgets(NULL, false);
    }
}

static void on_debug_play_wav_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    (void)user_data;
    if (g_desktop.debug_selected_wav_path[0] == '\0' ||
        access(g_desktop.debug_selected_wav_path, R_OK) != 0) {
        return;
    }
    const char *candidates[3] = { "pw-play", "aplay", "paplay" };
    gchar *player = NULL;
    for (size_t i = 0; i < 3u; ++i) {
        player = g_find_program_in_path(candidates[i]);
        if (player != NULL) {
            break;
        }
    }
    if (!player) {
        return;
    }
    gchar *argv[3];
    argv[0] = player;
    argv[1] = g_desktop.debug_selected_wav_path;
    argv[2] = NULL;
    (void)g_spawn_async(
        NULL,
        argv,
        NULL,
        (GSpawnFlags)(G_SPAWN_STDOUT_TO_DEV_NULL | G_SPAWN_STDERR_TO_DEV_NULL),
        NULL,
        NULL,
        NULL,
        NULL
    );
    g_free(player);
}

static void on_debug_clear_history_clicked(GtkButton *btn, gpointer user_data) {
    (void)btn;
    (void)user_data;
    push_tray_action(VF_LINUX_TRAY_ACTION_CLEAR_DEBUG_HISTORY);
}

static void append_debug_tree_column(
    GtkTreeView *tree,
    const char *title,
    int model_col,
    bool tabular_mono,
    bool expand,
    int min_width
) {
    GtkCellRenderer *renderer = gtk_cell_renderer_text_new();
    if (tabular_mono) {
        PangoAttrList *attrs = create_tabular_monospace_attrs();
        g_object_set(renderer, "attributes", attrs, "xalign", 1.0f, NULL);
        pango_attr_list_unref(attrs);
    }
    if (expand) {
        g_object_set(renderer, "ellipsize", PANGO_ELLIPSIZE_END, NULL);
    }
    GtkTreeViewColumn *col = gtk_tree_view_column_new_with_attributes(
        title,
        renderer,
        "text", model_col,
        NULL
    );
    gtk_tree_view_column_set_resizable(col, TRUE);
    gtk_tree_view_column_set_expand(col, expand ? TRUE : FALSE);
    if (min_width > 0) {
        gtk_tree_view_column_set_min_width(col, min_width);
    }
    gtk_tree_view_append_column(tree, col);
}

static void refresh_debug_inspector_widgets(bool repopulate_rows) {
    if (!g_desktop.debug_window) {
        return;
    }

    const VfLinuxDebugInspectorState *st = &g_desktop.debug_state;
    char ver_buf[96];
    snprintf(
        ver_buf,
        sizeof(ver_buf),
        "%s · Debug Inspector",
        st->version_utf8[0] != '\0' ? st->version_utf8 : "VoxFlow v0.1.14"
    );
    gtk_label_set_text(GTK_LABEL(g_desktop.debug_version_label), ver_buf);

    gtk_label_set_text(
        GTK_LABEL(g_desktop.debug_hw_label),
        st->hardware_utf8[0] != '\0' ? st->hardware_utf8 : "Auto Hardware Profile"
    );

    char sess_buf[160];
    if (st->secure_field_active) {
        snprintf(
            sess_buf,
            sizeof(sess_buf),
            "%.60s  [Password Shield: 0 WAV / 0 Log]",
            st->session_state_utf8[0] != '\0' ? st->session_state_utf8 : "Idle"
        );
    } else {
        snprintf(
            sess_buf,
            sizeof(sess_buf),
            "%.60s",
            st->session_state_utf8[0] != '\0' ? st->session_state_utf8 : "Idle"
        );
    }
    gtk_label_set_text(GTK_LABEL(g_desktop.debug_session_label), sess_buf);

    char rms_buf[192];
    float rms_val = isfinite(st->rms_dbfs) ? st->rms_dbfs : -96.0f;
    snprintf(
        rms_buf,
        sizeof(rms_buf),
        "%+6.1f dBFS   |   Input: %.90s",
        (double)rms_val,
        st->audio_backend_utf8[0] != '\0' ? st->audio_backend_utf8 : "closed_idle"
    );
    gtk_label_set_text(GTK_LABEL(g_desktop.debug_rms_label), rms_buf);

    char bean_batt[32];
    if (st->bean_battery_pct >= 0 && st->bean_battery_pct <= 100) {
        if (st->case_battery_pct >= 0 && st->case_battery_pct <= 100) {
            snprintf(
                bean_batt,
                sizeof(bean_batt),
                "%d%% (Case %d%%)",
                (int)st->bean_battery_pct,
                (int)st->case_battery_pct
            );
        } else {
            snprintf(bean_batt, sizeof(bean_batt), "%d%%", (int)st->bean_battery_pct);
        }
    } else {
        snprintf(bean_batt, sizeof(bean_batt), "%s", "n/a");
    }

    char bean_buf[320];
    snprintf(
        bean_buf,
        sizeof(bean_buf),
        "Phase: %-14s | Batt: %-15s | MAC: %-17s | FW: %-6s | Hot-Mic: %-3s | %.80s",
        bean_phase_short_label(st->bean_phase_tag),
        bean_batt,
        st->bean_mac_utf8[0] != '\0' ? st->bean_mac_utf8 : "none",
        st->bean_firmware_utf8[0] != '\0' ? st->bean_firmware_utf8 : "none",
        st->bean_hot_mic_standby ? "on" : "off",
        st->bean_status_utf8[0] != '\0' ? st->bean_status_utf8 : "Not paired"
    );
    gtk_label_set_text(GTK_LABEL(g_desktop.debug_bean_label), bean_buf);

    if (g_desktop.debug_asr_badge_label) {
        const char *asr_badge_text = "Built-in ncnn ASR Ready";
        if (st->asr_model_tag == VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8) {
            asr_badge_text = (st->installed_asr_mask & (1u << VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8)) != 0u
                ? "Qwen3-ASR-0.6B-INT8 Ready"
                : "Absent (--download-model qwen3-asr-0.6b-int8)";
        } else if (st->asr_model_tag == VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8) {
            asr_badge_text = (st->installed_asr_mask & (1u << VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8)) != 0u
                ? "Qwen3-ASR-1.7B-INT8 Ready"
                : "Absent (--download-model qwen3-asr-1.7b-int8)";
        }
        gtk_label_set_text(GTK_LABEL(g_desktop.debug_asr_badge_label), asr_badge_text);
    }

    const char *qwen_badge_text = "Qwen SLM Absent (Fallback Rule-Only)";
    if (st->qwen_backend_tag == VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8) {
        qwen_badge_text = (st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8)) != 0u
            ? "Qwen3.5-4B-INT8 Ready"
            : "Absent (--download-model qwen3.5-4b-int8)";
    } else if (st->qwen_backend_tag == VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8) {
        qwen_badge_text = (st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8)) != 0u
            ? "Qwen3.5-2B-INT8 Ready"
            : "Absent (--download-model qwen3.5-2b-int8)";
    } else if (st->qwen_backend_tag == VF_QWEN_BACKEND_NCNN_INT8) {
        qwen_badge_text = ((st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_INT8)) != 0u || st->qwen_available)
            ? "Qwen3-0.6B-INT8 Ready"
            : "Qwen3-0.6B-INT8 Absent";
    } else {
        if ((st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8)) != 0u) {
            qwen_badge_text = "Auto · Qwen3.5-4B-INT8 Ready";
        } else if ((st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8)) != 0u) {
            qwen_badge_text = "Auto · Qwen3.5-2B-INT8 Ready";
        } else if ((st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_INT8)) != 0u || st->qwen_available) {
            qwen_badge_text = "Auto · Qwen3-0.6B-INT8 Ready";
        }
    }
    gtk_label_set_text(GTK_LABEL(g_desktop.debug_qwen_badge_label), qwen_badge_text);

    int want_asr = asr_tag_to_combo_idx(st->asr_model_tag);
    int want_qwen = qwen_tag_to_combo_idx(st->qwen_mode_tag);
    int want_qwen_backend = qwen_backend_tag_to_combo_idx(st->qwen_backend_tag);
    gboolean want_qwen_switch = qwen_mode_is_enabled_toggle(st->qwen_mode_tag) ? TRUE : FALSE;
    g_desktop.debug_suppress_cb = true;
    if (gtk_combo_box_get_active(GTK_COMBO_BOX(g_desktop.debug_asr_combo)) != want_asr) {
        gtk_combo_box_set_active(GTK_COMBO_BOX(g_desktop.debug_asr_combo), want_asr);
    }
    if (g_desktop.debug_qwen_switch &&
        gtk_switch_get_active(GTK_SWITCH(g_desktop.debug_qwen_switch)) != want_qwen_switch) {
        gtk_switch_set_active(GTK_SWITCH(g_desktop.debug_qwen_switch), want_qwen_switch);
    }
    if (gtk_combo_box_get_active(GTK_COMBO_BOX(g_desktop.debug_qwen_combo)) != want_qwen) {
        gtk_combo_box_set_active(GTK_COMBO_BOX(g_desktop.debug_qwen_combo), want_qwen);
    }
    if (g_desktop.debug_qwen_backend_combo &&
        gtk_combo_box_get_active(GTK_COMBO_BOX(g_desktop.debug_qwen_backend_combo)) != want_qwen_backend) {
        gtk_combo_box_set_active(GTK_COMBO_BOX(g_desktop.debug_qwen_backend_combo), want_qwen_backend);
    }
    g_desktop.debug_suppress_cb = false;

    if (g_desktop.debug_dl_asr_0_6b_btn) {
        bool installed = (st->installed_asr_mask & (1u << VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8)) != 0u;
        bool busy = (st->downloading_bundle_mask & VF_LINUX_PARETO_DL_BIT_ASR_0_6B) != 0u;
        gtk_button_set_label(
            GTK_BUTTON(g_desktop.debug_dl_asr_0_6b_btn),
            installed ? "Qwen3-ASR-0.6B Ready" : (busy ? "Downloading Qwen3-ASR-0.6B…" : "Download Qwen3-ASR-0.6B")
        );
        gtk_widget_set_sensitive(g_desktop.debug_dl_asr_0_6b_btn, (!installed && !busy) ? TRUE : FALSE);
    }
    if (g_desktop.debug_dl_asr_1_7b_btn) {
        bool installed = (st->installed_asr_mask & (1u << VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8)) != 0u;
        bool busy = (st->downloading_bundle_mask & VF_LINUX_PARETO_DL_BIT_ASR_1_7B) != 0u;
        gtk_button_set_label(
            GTK_BUTTON(g_desktop.debug_dl_asr_1_7b_btn),
            installed ? "Qwen3-ASR-1.7B Ready" : (busy ? "Downloading Qwen3-ASR-1.7B…" : "Download Qwen3-ASR-1.7B")
        );
        gtk_widget_set_sensitive(g_desktop.debug_dl_asr_1_7b_btn, (!installed && !busy) ? TRUE : FALSE);
    }
    if (g_desktop.debug_dl_qwen_2b_btn) {
        bool installed = (st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8)) != 0u;
        bool busy = (st->downloading_bundle_mask & VF_LINUX_PARETO_DL_BIT_QWEN_2B) != 0u;
        gtk_button_set_label(
            GTK_BUTTON(g_desktop.debug_dl_qwen_2b_btn),
            installed ? "Qwen3.5-2B Ready" : (busy ? "Downloading Qwen3.5-2B…" : "Download Qwen3.5-2B")
        );
        gtk_widget_set_sensitive(g_desktop.debug_dl_qwen_2b_btn, (!installed && !busy) ? TRUE : FALSE);
    }
    if (g_desktop.debug_dl_qwen_4b_btn) {
        bool installed = (st->installed_qwen_mask & (1u << VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8)) != 0u;
        bool busy = (st->downloading_bundle_mask & VF_LINUX_PARETO_DL_BIT_QWEN_4B) != 0u;
        gtk_button_set_label(
            GTK_BUTTON(g_desktop.debug_dl_qwen_4b_btn),
            installed ? "Qwen3.5-4B Ready" : (busy ? "Downloading Qwen3.5-4B…" : "Download Qwen3.5-4B")
        );
        gtk_widget_set_sensitive(g_desktop.debug_dl_qwen_4b_btn, (!installed && !busy) ? TRUE : FALSE);
    }

    if (!g_desktop.debug_workbench_seeded) {
        if (g_desktop.debug_magpie_url_entry && st->magpie_url_utf8[0] != '\0') {
            gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_magpie_url_entry), st->magpie_url_utf8);
        }
        if (g_desktop.debug_magpie_models_entry && st->magpie_models_utf8[0] != '\0') {
            gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_magpie_models_entry), st->magpie_models_utf8);
        }
        if (g_desktop.debug_hf_repo_entry && st->hf_repo_utf8[0] != '\0') {
            gtk_entry_set_text(GTK_ENTRY(g_desktop.debug_hf_repo_entry), st->hf_repo_utf8);
        }
        if (st->magpie_url_utf8[0] != '\0' || st->default_chart_html_utf8[0] != '\0') {
            g_desktop.debug_workbench_seeded = true;
        }
    }

    if (!repopulate_rows || !g_desktop.debug_list_store) {
        populate_selected_utterance_eval_widgets(find_debug_row_by_id(g_desktop.debug_selected_id), false);
        return;
    }

    uint64_t keep_id = g_desktop.debug_selected_id;
    gtk_list_store_clear(g_desktop.debug_list_store);

    GtkTreeIter select_iter;
    bool have_select_iter = false;
    GtkTreeIter first_iter;
    bool have_first_iter = false;

    for (size_t i = 0; i < g_desktop.debug_row_count; ++i) {
        const VfLinuxDebugUtteranceRow *row = &g_desktop.debug_rows[i];
        char id_str[32];
        char pipe_str[128];
        char dur_str[32];
        char rms_str[32];
        char lat_str[32];
        char raw_prev[256];
        char pol_prev[256];

        snprintf(id_str, sizeof(id_str), "#%llu", (unsigned long long)row->utterance_id);
        snprintf(
            pipe_str,
            sizeof(pipe_str),
            "%s · %s/%s (%s)",
            asr_model_short_label(row->asr_model_tag),
            qwen_mode_short_label(row->qwen_mode_tag),
            qwen_backend_short_label(row->qwen_backend_tag),
            polish_tier_short_label(row->polish_tier_tag)
        );
        snprintf(dur_str, sizeof(dur_str), "%llu ms", (unsigned long long)row->duration_ms);
        float row_rms = isfinite(row->rms_dbfs) ? row->rms_dbfs : -96.0f;
        snprintf(rms_str, sizeof(rms_str), "%+5.1f dB", (double)row_rms);
        snprintf(lat_str, sizeof(lat_str), "%llu ms", (unsigned long long)row->latency_ms);
        sanitize_single_line_preview(raw_prev, sizeof(raw_prev), row->raw_utf8);
        sanitize_single_line_preview(pol_prev, sizeof(pol_prev), row->polished_utf8);

        GtkTreeIter iter;
        gtk_list_store_append(g_desktop.debug_list_store, &iter);
        gtk_list_store_set(
            g_desktop.debug_list_store,
            &iter,
            VF_DBG_COL_ID_U64, (guint64)row->utterance_id,
            VF_DBG_COL_ID_STR, id_str,
            VF_DBG_COL_SOURCE, capture_source_short_label(row->source_tag),
            VF_DBG_COL_PIPELINE, pipe_str,
            VF_DBG_COL_DURATION, dur_str,
            VF_DBG_COL_RMS, rms_str,
            VF_DBG_COL_LATENCY, lat_str,
            VF_DBG_COL_RAW_PREVIEW, raw_prev,
            VF_DBG_COL_POLISHED_PREVIEW, pol_prev,
            VF_DBG_COL_RAW_FULL, row->raw_utf8,
            VF_DBG_COL_POLISHED_FULL, row->polished_utf8,
            VF_DBG_COL_WAV_PATH, row->wav_path_utf8,
            VF_DBG_COL_APP_PROFILE, row->app_profile_utf8,
            -1
        );
        if (i == 0) {
            first_iter = iter;
            have_first_iter = true;
        }
        if (keep_id != 0 && row->utterance_id == keep_id) {
            select_iter = iter;
            have_select_iter = true;
        }
    }

    GtkTreeSelection *sel = gtk_tree_view_get_selection(GTK_TREE_VIEW(g_desktop.debug_tree_view));
    if (have_select_iter) {
        gtk_tree_selection_select_iter(sel, &select_iter);
        populate_selected_utterance_eval_widgets(find_debug_row_by_id(g_desktop.debug_selected_id), true);
    } else if (have_first_iter) {
        gtk_tree_selection_select_iter(sel, &first_iter);
        populate_selected_utterance_eval_widgets(find_debug_row_by_id(g_desktop.debug_selected_id), true);
    } else {
        on_debug_tree_selection_changed(sel, NULL);
    }
}

static void ensure_debug_inspector_window_created(void) {
    if (g_desktop.debug_window || !ensure_tray_gtk_ready()) {
        return;
    }

    GtkWidget *win = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(win), "VoxFlow Debug Inspector");
    gtk_window_set_default_size(GTK_WINDOW(win), 1040, 820);
    g_signal_connect(win, "delete-event", G_CALLBACK(gtk_widget_hide_on_delete), NULL);

    GtkWidget *root = gtk_box_new(GTK_ORIENTATION_VERTICAL, 8);
    gtk_container_set_border_width(GTK_CONTAINER(root), 12);
    gtk_container_add(GTK_CONTAINER(win), root);

    GtkWidget *header_box = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 12);
    GtkWidget *ver_lbl = gtk_label_new("VoxFlow v0.1.14 · Debug Inspector");
    gtk_widget_set_halign(ver_lbl, GTK_ALIGN_START);
    apply_label_bold(ver_lbl);
    GtkWidget *hw_lbl = gtk_label_new("");
    gtk_widget_set_halign(hw_lbl, GTK_ALIGN_END);
    gtk_widget_set_hexpand(hw_lbl, TRUE);
    apply_label_tabular_monospace(hw_lbl);
    gtk_box_pack_start(GTK_BOX(header_box), ver_lbl, FALSE, FALSE, 0);
    gtk_box_pack_end(GTK_BOX(header_box), hw_lbl, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(root), header_box, FALSE, FALSE, 0);

    gtk_box_pack_start(GTK_BOX(root), gtk_separator_new(GTK_ORIENTATION_HORIZONTAL), FALSE, FALSE, 0);

    GtkWidget *telemetry_grid = gtk_grid_new();
    gtk_grid_set_row_spacing(GTK_GRID(telemetry_grid), 6);
    gtk_grid_set_column_spacing(GTK_GRID(telemetry_grid), 12);

    GtkWidget *sess_key = gtk_label_new("Session State");
    gtk_widget_set_halign(sess_key, GTK_ALIGN_START);
    apply_label_bold(sess_key);
    GtkWidget *sess_val = gtk_label_new("Idle");
    gtk_widget_set_halign(sess_val, GTK_ALIGN_START);
    apply_label_tabular_monospace(sess_val);

    GtkWidget *rms_key = gtk_label_new("Live Level");
    gtk_widget_set_halign(rms_key, GTK_ALIGN_START);
    apply_label_bold(rms_key);
    GtkWidget *rms_val = gtk_label_new("-96.0 dBFS");
    gtk_widget_set_halign(rms_val, GTK_ALIGN_START);
    apply_label_tabular_monospace(rms_val);

    GtkWidget *bean_key = gtk_label_new("Anker Bean BLE");
    gtk_widget_set_halign(bean_key, GTK_ALIGN_START);
    apply_label_bold(bean_key);
    GtkWidget *bean_val = gtk_label_new("Phase: Unpaired");
    gtk_widget_set_halign(bean_val, GTK_ALIGN_START);
    gtk_label_set_selectable(GTK_LABEL(bean_val), TRUE);
    apply_label_tabular_monospace(bean_val);

    gtk_grid_attach(GTK_GRID(telemetry_grid), sess_key, 0, 0, 1, 1);
    gtk_grid_attach(GTK_GRID(telemetry_grid), sess_val, 1, 0, 1, 1);
    gtk_grid_attach(GTK_GRID(telemetry_grid), rms_key, 0, 1, 1, 1);
    gtk_grid_attach(GTK_GRID(telemetry_grid), rms_val, 1, 1, 1, 1);
    gtk_grid_attach(GTK_GRID(telemetry_grid), bean_key, 0, 2, 1, 1);
    gtk_grid_attach(GTK_GRID(telemetry_grid), bean_val, 1, 2, 1, 1);
    gtk_box_pack_start(GTK_BOX(root), telemetry_grid, FALSE, FALSE, 0);

    gtk_box_pack_start(GTK_BOX(root), gtk_separator_new(GTK_ORIENTATION_HORIZONTAL), FALSE, FALSE, 0);

    GtkWidget *controls_grid = gtk_grid_new();
    gtk_grid_set_row_spacing(GTK_GRID(controls_grid), 6);
    gtk_grid_set_column_spacing(GTK_GRID(controls_grid), 12);

    GtkWidget *asr_key = gtk_label_new("ASR Model");
    gtk_widget_set_halign(asr_key, GTK_ALIGN_START);
    apply_label_bold(asr_key);
    GtkWidget *asr_combo = gtk_combo_box_text_new();
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(asr_combo), "auto", "Auto (Non-Streaming SenseVoiceSmall-INT8 + VAD)");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(asr_combo), "ncnn-sense-voice-int8", "ncnn · SenseVoiceSmall-INT8");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(asr_combo), "ncnn-zipformer-bilingual", "ncnn · Streaming Zipformer Bilingual");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(asr_combo), "ncnn-qwen3-asr-0.6b-int8", "ncnn · Qwen3-ASR-0.6B-INT8 (Audio-LLM)");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(asr_combo), "ncnn-qwen3-asr-1.7b-int8", "ncnn · Qwen3-ASR-1.7B-INT8 (Audio-LLM)");
    gtk_combo_box_set_active(GTK_COMBO_BOX(asr_combo), 0);
    g_signal_connect(asr_combo, "changed", G_CALLBACK(on_debug_asr_combo_changed), NULL);

    GtkWidget *asr_badge = gtk_label_new("");
    gtk_widget_set_halign(asr_badge, GTK_ALIGN_START);
    apply_label_tabular_monospace(asr_badge);

    GtkWidget *qwen_key = gtk_label_new("Qwen Polish");
    gtk_widget_set_halign(qwen_key, GTK_ALIGN_START);
    apply_label_bold(qwen_key);

    GtkWidget *qwen_row_box = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 10);
    GtkWidget *qwen_switch = gtk_switch_new();
    gtk_widget_set_valign(qwen_switch, GTK_ALIGN_CENTER);
    gtk_switch_set_active(GTK_SWITCH(qwen_switch), TRUE);
    g_signal_connect(qwen_switch, "notify::active", G_CALLBACK(on_debug_qwen_switch_active_notify), NULL);

    GtkWidget *qwen_combo = gtk_combo_box_text_new();
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_combo), "auto", "Auto (Smart Router + Qwen SLM)");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_combo), "on", "Force On (Always Run Qwen SLM)");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_combo), "off", "Off Rule-Only (Deterministic FastPolish)");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_combo), "bypass", "Bypass Raw (Trimmed ASR Output)");
    gtk_combo_box_set_active(GTK_COMBO_BOX(qwen_combo), 0);
    g_signal_connect(qwen_combo, "changed", G_CALLBACK(on_debug_qwen_combo_changed), NULL);

    GtkWidget *qwen_backend_key = gtk_label_new("Qwen SLM Model");
    gtk_widget_set_valign(qwen_backend_key, GTK_ALIGN_CENTER);
    apply_label_bold(qwen_backend_key);

    GtkWidget *qwen_backend_combo = gtk_combo_box_text_new();
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_backend_combo), "auto", "Auto");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_backend_combo), "ncnn-qwen3-0.6b-int8", "Qwen3-0.6B-INT8");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_backend_combo), "ncnn-qwen3.5-2b-int8", "Qwen3.5-2B-INT8 Homophone Fix");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(qwen_backend_combo), "ncnn-qwen3.5-4b-int8", "Qwen3.5-4B-INT8 Homophone Fix");
    gtk_combo_box_set_active(GTK_COMBO_BOX(qwen_backend_combo), 0);
    g_signal_connect(qwen_backend_combo, "changed", G_CALLBACK(on_debug_qwen_backend_combo_changed), NULL);

    gtk_box_pack_start(GTK_BOX(qwen_row_box), qwen_switch, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(qwen_row_box), qwen_combo, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(qwen_row_box), qwen_backend_key, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(qwen_row_box), qwen_backend_combo, FALSE, FALSE, 0);

    GtkWidget *qwen_badge = gtk_label_new("");
    gtk_widget_set_halign(qwen_badge, GTK_ALIGN_START);
    apply_label_tabular_monospace(qwen_badge);

    gtk_grid_attach(GTK_GRID(controls_grid), asr_key, 0, 0, 1, 1);
    gtk_grid_attach(GTK_GRID(controls_grid), asr_combo, 1, 0, 1, 1);
    gtk_grid_attach(GTK_GRID(controls_grid), asr_badge, 2, 0, 1, 1);
    gtk_grid_attach(GTK_GRID(controls_grid), qwen_key, 0, 1, 1, 1);
    gtk_grid_attach(GTK_GRID(controls_grid), qwen_row_box, 1, 1, 1, 1);
    gtk_grid_attach(GTK_GRID(controls_grid), qwen_badge, 2, 1, 1, 1);

    GtkWidget *dl_key = gtk_label_new("Pareto Bundles");
    gtk_widget_set_halign(dl_key, GTK_ALIGN_START);
    apply_label_bold(dl_key);

    GtkWidget *dl_box = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 6);
    GtkWidget *dl_asr_0_6b_btn = gtk_button_new_with_label("Download Qwen3-ASR-0.6B");
    g_signal_connect(
        dl_asr_0_6b_btn,
        "clicked",
        G_CALLBACK(on_debug_download_bundle_clicked),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_0_6B)
    );
    GtkWidget *dl_asr_1_7b_btn = gtk_button_new_with_label("Download Qwen3-ASR-1.7B");
    g_signal_connect(
        dl_asr_1_7b_btn,
        "clicked",
        G_CALLBACK(on_debug_download_bundle_clicked),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_1_7B)
    );
    GtkWidget *dl_qwen_2b_btn = gtk_button_new_with_label("Download Qwen3.5-2B");
    g_signal_connect(
        dl_qwen_2b_btn,
        "clicked",
        G_CALLBACK(on_debug_download_bundle_clicked),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_2B)
    );
    GtkWidget *dl_qwen_4b_btn = gtk_button_new_with_label("Download Qwen3.5-4B");
    g_signal_connect(
        dl_qwen_4b_btn,
        "clicked",
        G_CALLBACK(on_debug_download_bundle_clicked),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_4B)
    );
    gtk_box_pack_start(GTK_BOX(dl_box), dl_asr_0_6b_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(dl_box), dl_asr_1_7b_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(dl_box), dl_qwen_2b_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(dl_box), dl_qwen_4b_btn, FALSE, FALSE, 0);

    gtk_grid_attach(GTK_GRID(controls_grid), dl_key, 0, 2, 1, 1);
    gtk_grid_attach(GTK_GRID(controls_grid), dl_box, 1, 2, 2, 1);
    gtk_box_pack_start(GTK_BOX(root), controls_grid, FALSE, FALSE, 0);

    GtkListStore *store = gtk_list_store_new(
        VF_DBG_NUM_COLS,
        G_TYPE_UINT64,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING
    );
    GtkWidget *tree = gtk_tree_view_new_with_model(GTK_TREE_MODEL(store));
    g_object_unref(store);
    gtk_tree_view_set_headers_visible(GTK_TREE_VIEW(tree), TRUE);

    append_debug_tree_column(GTK_TREE_VIEW(tree), "#", VF_DBG_COL_ID_STR, true, false, 52);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "Source", VF_DBG_COL_SOURCE, false, false, 92);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "Pipeline", VF_DBG_COL_PIPELINE, false, false, 200);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "Duration", VF_DBG_COL_DURATION, true, false, 84);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "RMS", VF_DBG_COL_RMS, true, false, 82);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "Latency", VF_DBG_COL_LATENCY, true, false, 80);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "Raw ASR", VF_DBG_COL_RAW_PREVIEW, false, true, 140);
    append_debug_tree_column(GTK_TREE_VIEW(tree), "Polished", VF_DBG_COL_POLISHED_PREVIEW, false, true, 140);

    GtkTreeSelection *sel = gtk_tree_view_get_selection(GTK_TREE_VIEW(tree));
    gtk_tree_selection_set_mode(sel, GTK_SELECTION_SINGLE);
    g_signal_connect(sel, "changed", G_CALLBACK(on_debug_tree_selection_changed), NULL);

    GtkWidget *scroll = gtk_scrolled_window_new(NULL, NULL);
    gtk_scrolled_window_set_policy(
        GTK_SCROLLED_WINDOW(scroll),
        GTK_POLICY_AUTOMATIC,
        GTK_POLICY_AUTOMATIC
    );
    gtk_scrolled_window_set_shadow_type(GTK_SCROLLED_WINDOW(scroll), GTK_SHADOW_IN);
    gtk_widget_set_vexpand(scroll, TRUE);
    gtk_container_add(GTK_CONTAINER(scroll), tree);
    gtk_box_pack_start(GTK_BOX(root), scroll, TRUE, TRUE, 0);

    GtkWidget *detail_grid = gtk_grid_new();
    gtk_grid_set_row_spacing(GTK_GRID(detail_grid), 4);
    gtk_grid_set_column_spacing(GTK_GRID(detail_grid), 10);

    GtkWidget *meta_lbl = gtk_label_new("Select a non-secure utterance above to inspect transcripts and WAV audio.");
    gtk_widget_set_halign(meta_lbl, GTK_ALIGN_START);
    gtk_label_set_selectable(GTK_LABEL(meta_lbl), TRUE);
    gtk_label_set_ellipsize(GTK_LABEL(meta_lbl), PANGO_ELLIPSIZE_MIDDLE);
    apply_label_tabular_monospace(meta_lbl);

    GtkWidget *raw_key = gtk_label_new("Raw ASR");
    gtk_widget_set_halign(raw_key, GTK_ALIGN_START);
    apply_label_bold(raw_key);
    GtkWidget *raw_val = gtk_label_new("-");
    gtk_widget_set_halign(raw_val, GTK_ALIGN_START);
    gtk_widget_set_hexpand(raw_val, TRUE);
    gtk_label_set_line_wrap(GTK_LABEL(raw_val), TRUE);
    gtk_label_set_selectable(GTK_LABEL(raw_val), TRUE);

    GtkWidget *pol_key = gtk_label_new("Polished");
    gtk_widget_set_halign(pol_key, GTK_ALIGN_START);
    apply_label_bold(pol_key);
    GtkWidget *pol_val = gtk_label_new("-");
    gtk_widget_set_halign(pol_val, GTK_ALIGN_START);
    gtk_widget_set_hexpand(pol_val, TRUE);
    gtk_label_set_line_wrap(GTK_LABEL(pol_val), TRUE);
    gtk_label_set_selectable(GTK_LABEL(pol_val), TRUE);

    gtk_grid_attach(GTK_GRID(detail_grid), meta_lbl, 0, 0, 2, 1);
    gtk_grid_attach(GTK_GRID(detail_grid), raw_key, 0, 1, 1, 1);
    gtk_grid_attach(GTK_GRID(detail_grid), raw_val, 1, 1, 1, 1);
    gtk_grid_attach(GTK_GRID(detail_grid), pol_key, 0, 2, 1, 1);
    gtk_grid_attach(GTK_GRID(detail_grid), pol_val, 1, 2, 1, 1);
    gtk_box_pack_start(GTK_BOX(root), detail_grid, FALSE, FALSE, 0);

    gtk_box_pack_start(GTK_BOX(root), gtk_separator_new(GTK_ORIENTATION_HORIZONTAL), FALSE, FALSE, 0);

    GtkWidget *eval_box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 6);
    GtkWidget *eval_inputs_row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
    GtkWidget *exp_lbl = gtk_label_new("Expected Transcript");
    apply_label_bold(exp_lbl);
    GtkWidget *expected_entry = gtk_entry_new();
    gtk_entry_set_placeholder_text(
        GTK_ENTRY(expected_entry),
        "Reference expected transcript for 100% - MER%, CER, WER, and Zero-Edit"
    );
    gtk_widget_set_hexpand(expected_entry, TRUE);

    GtkWidget *magpie_url_lbl = gtk_label_new("Magpie URL");
    apply_label_bold(magpie_url_lbl);
    GtkWidget *magpie_url_entry = gtk_entry_new();
    gtk_entry_set_text(GTK_ENTRY(magpie_url_entry), "http://127.0.0.1:3425/v1");
    gtk_entry_set_width_chars(GTK_ENTRY(magpie_url_entry), 24);

    GtkWidget *magpie_models_lbl = gtk_label_new("Remote Models");
    apply_label_bold(magpie_models_lbl);
    GtkWidget *magpie_models_entry = gtk_entry_new();
    gtk_entry_set_placeholder_text(
        GTK_ENTRY(magpie_models_entry),
        "openai/gpt-4o-transcribe, polish:openai/gpt-4.1-mini"
    );
    gtk_entry_set_width_chars(GTK_ENTRY(magpie_models_entry), 28);

    gtk_box_pack_start(GTK_BOX(eval_inputs_row), exp_lbl, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_inputs_row), expected_entry, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(eval_inputs_row), magpie_url_lbl, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_inputs_row), magpie_url_entry, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_inputs_row), magpie_models_lbl, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_inputs_row), magpie_models_entry, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_box), eval_inputs_row, FALSE, FALSE, 0);

    GtkWidget *eval_actions_row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
    GtkWidget *run_eval_btn = gtk_button_new_with_label("Run Multi-Model Eval & Build Pareto Chart");
    gtk_widget_set_sensitive(run_eval_btn, FALSE);
    g_signal_connect(run_eval_btn, "clicked", G_CALLBACK(on_debug_run_eval_clicked), NULL);

    GtkWidget *open_chart_btn = gtk_button_new_with_label("Open Pareto Chart (HTML)");
    gtk_widget_set_sensitive(open_chart_btn, FALSE);
    g_signal_connect(open_chart_btn, "clicked", G_CALLBACK(on_debug_open_pareto_chart_clicked), NULL);

    gtk_box_pack_start(GTK_BOX(eval_actions_row), run_eval_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_actions_row), open_chart_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(eval_box), eval_actions_row, FALSE, FALSE, 0);

    GtkListStore *eval_store = gtk_list_store_new(
        VF_EVAL_NUM_COLS,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING,
        G_TYPE_STRING
    );
    GtkWidget *eval_tree = gtk_tree_view_new_with_model(GTK_TREE_MODEL(eval_store));
    g_object_unref(eval_store);
    gtk_tree_view_set_headers_visible(GTK_TREE_VIEW(eval_tree), TRUE);
    append_debug_tree_column(GTK_TREE_VIEW(eval_tree), "Pipeline", VF_EVAL_COL_PIPELINE, false, false, 230);
    append_debug_tree_column(GTK_TREE_VIEW(eval_tree), "Weight", VF_EVAL_COL_WEIGHT, true, false, 88);
    append_debug_tree_column(GTK_TREE_VIEW(eval_tree), "Latency", VF_EVAL_COL_LATENCY, true, false, 84);
    append_debug_tree_column(GTK_TREE_VIEW(eval_tree), "100% - MER%", VF_EVAL_COL_ACCURACY, true, false, 96);
    append_debug_tree_column(GTK_TREE_VIEW(eval_tree), "Zero-Edit", VF_EVAL_COL_ZERO_EDIT, true, false, 78);
    append_debug_tree_column(GTK_TREE_VIEW(eval_tree), "Transcript Output", VF_EVAL_COL_TRANSCRIPT, false, true, 180);

    GtkWidget *eval_scroll = gtk_scrolled_window_new(NULL, NULL);
    gtk_scrolled_window_set_policy(
        GTK_SCROLLED_WINDOW(eval_scroll),
        GTK_POLICY_AUTOMATIC,
        GTK_POLICY_AUTOMATIC
    );
    gtk_scrolled_window_set_shadow_type(GTK_SCROLLED_WINDOW(eval_scroll), GTK_SHADOW_IN);
    gtk_widget_set_size_request(eval_scroll, -1, 128);
    gtk_widget_set_vexpand(eval_scroll, TRUE);
    gtk_container_add(GTK_CONTAINER(eval_scroll), eval_tree);
    gtk_box_pack_start(GTK_BOX(eval_box), eval_scroll, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(root), eval_box, TRUE, TRUE, 0);

    GtkWidget *fb_row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
    GtkWidget *tag_lbl = gtk_label_new("Feedback Tags");
    apply_label_bold(tag_lbl);
    GtkWidget *tag_combo = gtk_combo_box_text_new();
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "none", "Add Error Tag…");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "homophone", "homophone");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "tech_term", "tech_term");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "zh_en_code_switch", "zh_en_code_switch");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "vad_cutoff", "vad_cutoff");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "mic_noise_gain", "mic_noise_gain");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "hallucination", "hallucination");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "accent_whisper", "accent_whisper");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "self_correction_missed", "self_correction_missed");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "polish_over_edit", "polish_over_edit");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "punctuation_itn", "punctuation_itn");
    gtk_combo_box_text_append(GTK_COMBO_BOX_TEXT(tag_combo), "wrong_tone_profile", "wrong_tone_profile");
    gtk_combo_box_set_active(GTK_COMBO_BOX(tag_combo), 0);
    g_signal_connect(tag_combo, "changed", G_CALLBACK(on_debug_error_tag_combo_changed), NULL);

    GtkWidget *tags_entry = gtk_entry_new();
    gtk_entry_set_placeholder_text(GTK_ENTRY(tags_entry), "homophone, tech_term");
    gtk_widget_set_hexpand(tags_entry, TRUE);

    GtkWidget *include_ctx_check = gtk_check_button_new_with_label("Include App Context");

    GtkWidget *hf_repo_entry = gtk_entry_new();
    gtk_entry_set_placeholder_text(GTK_ENTRY(hf_repo_entry), "<user>/voxflow-eval-vault");
    gtk_entry_set_width_chars(GTK_ENTRY(hf_repo_entry), 22);

    GtkWidget *save_case_btn = gtk_button_new_with_label("Save to Local Eval Set");
    gtk_widget_set_sensitive(save_case_btn, FALSE);
    g_signal_connect(save_case_btn, "clicked", G_CALLBACK(on_debug_save_case_clicked), NULL);

    GtkWidget *upload_hf_btn = gtk_button_new_with_label("Upload Recording (hf CLI)");
    gtk_widget_set_sensitive(upload_hf_btn, FALSE);
    g_signal_connect(upload_hf_btn, "clicked", G_CALLBACK(on_debug_upload_hf_clicked), NULL);

    gtk_box_pack_start(GTK_BOX(fb_row), tag_lbl, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(fb_row), tag_combo, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(fb_row), tags_entry, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(fb_row), include_ctx_check, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(fb_row), hf_repo_entry, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(fb_row), save_case_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(fb_row), upload_hf_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(root), fb_row, FALSE, FALSE, 0);

    GtkWidget *btn_bar = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 8);
    GtkWidget *play_btn = gtk_button_new_with_label("Play Selected WAV");
    gtk_widget_set_sensitive(play_btn, FALSE);
    g_signal_connect(play_btn, "clicked", G_CALLBACK(on_debug_play_wav_clicked), NULL);

    GtkWidget *clear_btn = gtk_button_new_with_label("Clear History");
    g_signal_connect(clear_btn, "clicked", G_CALLBACK(on_debug_clear_history_clicked), NULL);

    GtkWidget *shield_note = gtk_label_new("Password Shield fields record 0 WAVs and 0 transcripts (ring cap 20).");
    gtk_widget_set_halign(shield_note, GTK_ALIGN_END);
    gtk_widget_set_hexpand(shield_note, TRUE);
    gtk_label_set_selectable(GTK_LABEL(shield_note), TRUE);
    gtk_label_set_ellipsize(GTK_LABEL(shield_note), PANGO_ELLIPSIZE_MIDDLE);

    gtk_box_pack_start(GTK_BOX(btn_bar), play_btn, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(btn_bar), clear_btn, FALSE, FALSE, 0);
    gtk_box_pack_end(GTK_BOX(btn_bar), shield_note, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(root), btn_bar, FALSE, FALSE, 0);

    g_desktop.debug_window = win;
    g_desktop.debug_version_label = ver_lbl;
    g_desktop.debug_hw_label = hw_lbl;
    g_desktop.debug_session_label = sess_val;
    g_desktop.debug_rms_label = rms_val;
    g_desktop.debug_bean_label = bean_val;
    g_desktop.debug_asr_combo = asr_combo;
    g_desktop.debug_asr_badge_label = asr_badge;
    g_desktop.debug_qwen_switch = qwen_switch;
    g_desktop.debug_qwen_combo = qwen_combo;
    g_desktop.debug_qwen_backend_combo = qwen_backend_combo;
    g_desktop.debug_qwen_badge_label = qwen_badge;
    g_desktop.debug_dl_asr_0_6b_btn = dl_asr_0_6b_btn;
    g_desktop.debug_dl_asr_1_7b_btn = dl_asr_1_7b_btn;
    g_desktop.debug_dl_qwen_2b_btn = dl_qwen_2b_btn;
    g_desktop.debug_dl_qwen_4b_btn = dl_qwen_4b_btn;
    g_desktop.debug_list_store = store;
    g_desktop.debug_tree_view = tree;
    g_desktop.debug_detail_meta_label = meta_lbl;
    g_desktop.debug_detail_raw_label = raw_val;
    g_desktop.debug_detail_polished_label = pol_val;
    g_desktop.debug_expected_entry = expected_entry;
    g_desktop.debug_magpie_url_entry = magpie_url_entry;
    g_desktop.debug_magpie_models_entry = magpie_models_entry;
    g_desktop.debug_run_eval_btn = run_eval_btn;
    g_desktop.debug_open_chart_btn = open_chart_btn;
    g_desktop.debug_eval_list_store = eval_store;
    g_desktop.debug_eval_tree_view = eval_tree;
    g_desktop.debug_error_tag_combo = tag_combo;
    g_desktop.debug_error_tags_entry = tags_entry;
    g_desktop.debug_include_ctx_check = include_ctx_check;
    g_desktop.debug_hf_repo_entry = hf_repo_entry;
    g_desktop.debug_save_case_btn = save_case_btn;
    g_desktop.debug_upload_hf_btn = upload_hf_btn;
    g_desktop.debug_play_btn = play_btn;
    g_desktop.debug_clear_btn = clear_btn;
    g_desktop.debug_workbench_status_label = shield_note;

    refresh_debug_inspector_widgets(true);
}

void vf_linux_desktop_open_debug_inspector(void) {
    ensure_debug_inspector_window_created();
    if (!g_desktop.debug_window) {
        return;
    }
    refresh_debug_inspector_widgets(true);
    gtk_widget_show_all(g_desktop.debug_window);
    gtk_window_present(GTK_WINDOW(g_desktop.debug_window));
    vf_linux_desktop_pump_events();
}

void vf_linux_desktop_sync_debug_inspector(
    const VfLinuxDebugInspectorState *state,
    const VfLinuxDebugUtteranceRow *rows,
    size_t row_count,
    bool rows_changed
) {
    if (!state) {
        return;
    }
    g_desktop.debug_state = *state;
    g_desktop.debug_state.version_utf8[VF_LINUX_DEBUG_VERSION_CAP - 1u] = '\0';
    g_desktop.debug_state.hardware_utf8[VF_LINUX_DEBUG_HARDWARE_CAP - 1u] = '\0';
    g_desktop.debug_state.session_state_utf8[VF_LINUX_DEBUG_SESSION_CAP - 1u] = '\0';
    g_desktop.debug_state.audio_backend_utf8[VF_LINUX_DEBUG_AUDIO_CAP - 1u] = '\0';
    g_desktop.debug_state.bean_mac_utf8[VF_BEAN_MAC_UTF8_CAP - 1u] = '\0';
    g_desktop.debug_state.bean_firmware_utf8[VF_BEAN_FIRMWARE_UTF8_CAP - 1u] = '\0';
    g_desktop.debug_state.bean_status_utf8[VF_BEAN_STATUS_UTF8_CAP - 1u] = '\0';
    g_desktop.debug_state.magpie_url_utf8[VF_LINUX_DEBUG_PATH_CAP - 1u] = '\0';
    g_desktop.debug_state.magpie_models_utf8[VF_LINUX_DEBUG_TEXT_CAP - 1u] = '\0';
    g_desktop.debug_state.hf_repo_utf8[VF_LINUX_DEBUG_APP_CAP - 1u] = '\0';
    g_desktop.debug_state.workbench_status_utf8[VF_LINUX_DEBUG_TEXT_CAP - 1u] = '\0';
    g_desktop.debug_state.default_chart_html_utf8[VF_LINUX_DEBUG_PATH_CAP - 1u] = '\0';

    if (rows_changed) {
        size_t copy_n = row_count;
        if (copy_n > VF_LINUX_DEBUG_MAX_ROWS) {
            copy_n = VF_LINUX_DEBUG_MAX_ROWS;
        }
        if (rows && copy_n > 0) {
            memcpy(g_desktop.debug_rows, rows, copy_n * sizeof(VfLinuxDebugUtteranceRow));
            for (size_t i = 0; i < copy_n; ++i) {
                g_desktop.debug_rows[i].app_profile_utf8[VF_LINUX_DEBUG_APP_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].raw_utf8[VF_LINUX_DEBUG_TEXT_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].polished_utf8[VF_LINUX_DEBUG_TEXT_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].wav_path_utf8[VF_LINUX_DEBUG_PATH_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].expected_utf8[VF_LINUX_DEBUG_TEXT_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].error_tags_utf8[VF_LINUX_DEBUG_APP_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].saved_case_dir_utf8[VF_LINUX_DEBUG_PATH_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].hf_dataset_url_utf8[VF_LINUX_DEBUG_PATH_CAP - 1u] = '\0';
                g_desktop.debug_rows[i].chart_html_path_utf8[VF_LINUX_DEBUG_PATH_CAP - 1u] = '\0';
                if (g_desktop.debug_rows[i].eval_cell_count > VF_LINUX_DEBUG_MAX_EVAL_CELLS) {
                    g_desktop.debug_rows[i].eval_cell_count = VF_LINUX_DEBUG_MAX_EVAL_CELLS;
                }
                for (uint32_t c = 0; c < g_desktop.debug_rows[i].eval_cell_count; ++c) {
                    g_desktop.debug_rows[i].eval_cells[c].pipeline_utf8[VF_LINUX_DEBUG_APP_CAP - 1u] = '\0';
                    g_desktop.debug_rows[i].eval_cells[c].transcript_utf8[VF_LINUX_DEBUG_TEXT_CAP - 1u] = '\0';
                }
            }
        }
        g_desktop.debug_row_count = rows ? copy_n : 0u;
    }

    refresh_debug_inspector_widgets(rows_changed);
}

static void on_tray_qwen_toggle_activate(GtkCheckMenuItem *item, gpointer user_data) {
    (void)user_data;
    if (g_desktop.tray_suppress_cb) {
        return;
    }
    gboolean active = gtk_check_menu_item_get_active(item);
    push_tray_action(
        active ? VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON : VF_LINUX_TRAY_ACTION_SET_QWEN_OFF
    );
}

static void on_tray_menu_item_activate(GtkMenuItem *item, gpointer user_data) {
    (void)item;
    if (g_desktop.tray_suppress_cb) {
        return;
    }
    uint32_t tag = (uint32_t)GPOINTER_TO_UINT(user_data);
    push_tray_action(tag);
    if (tag == VF_LINUX_TRAY_ACTION_OPEN_DEBUG) {
        vf_linux_desktop_open_debug_inspector();
    }
}

static void position_sni_tray_menu(
    GtkMenu *menu,
    gint *x,
    gint *y,
    gboolean *push_in,
    gpointer user_data
) {
    (void)menu;
    (void)user_data;
    if (x && (g_desktop.tray_popup_x != 0 || g_desktop.tray_popup_y != 0)) {
        *x = g_desktop.tray_popup_x;
    }
    if (y && (g_desktop.tray_popup_x != 0 || g_desktop.tray_popup_y != 0)) {
        *y = g_desktop.tray_popup_y;
    }
    if (push_in) {
        *push_in = TRUE;
    }
}

static void popup_sni_tray_menu(gint popup_x, gint popup_y) {
    if (!ensure_tray_gtk_ready()) {
        return;
    }
    if (g_desktop.tray_menu) {
        gtk_widget_destroy(g_desktop.tray_menu);
        g_desktop.tray_menu = NULL;
    }

    GtkWidget *menu = gtk_menu_new();
    gtk_menu_shell_set_take_focus(GTK_MENU_SHELL(menu), FALSE);

    char header_buf[192];
    const char *status_line = g_desktop.bean_status_utf8[0] != '\0'
        ? g_desktop.bean_status_utf8
        : "Not paired";
    if (g_desktop.bean_battery_pct >= 0 && g_desktop.bean_battery_pct <= 100) {
        snprintf(
            header_buf,
            sizeof(header_buf),
            "Anker Bean: %.110s (%d%%)",
            status_line,
            (int)g_desktop.bean_battery_pct
        );
    } else {
        snprintf(header_buf, sizeof(header_buf), "Anker Bean: %.120s", status_line);
    }

    GtkWidget *header_item = gtk_menu_item_new_with_label(header_buf);
    gtk_widget_set_sensitive(header_item, FALSE);
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), header_item);
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), gtk_separator_menu_item_new());

    GtkWidget *pair_item = gtk_menu_item_new_with_label("Pair Anker Recording Bean");
    g_signal_connect(
        pair_item,
        "activate",
        G_CALLBACK(on_tray_menu_item_activate),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_PAIR_BEAN)
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), pair_item);

    g_desktop.tray_suppress_cb = true;
    GtkWidget *hot_mic_item = gtk_check_menu_item_new_with_label("Clamshell Hot-Mic Standby");
    gtk_check_menu_item_set_active(
        GTK_CHECK_MENU_ITEM(hot_mic_item),
        g_desktop.bean_hot_mic_standby ? TRUE : FALSE
    );
    g_signal_connect(
        hot_mic_item,
        "toggled",
        G_CALLBACK(on_tray_menu_item_activate),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC)
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), hot_mic_item);
    g_desktop.tray_suppress_cb = false;

    GtkWidget *unpair_item = gtk_menu_item_new_with_label("Unpair Anker Recording Bean");
    gtk_widget_set_sensitive(
        unpair_item,
        g_desktop.bean_phase_tag != VF_BEAN_PHASE_UNPAIRED ? TRUE : FALSE
    );
    g_signal_connect(
        unpair_item,
        "activate",
        G_CALLBACK(on_tray_menu_item_activate),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_UNPAIR_BEAN)
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), unpair_item);

    gtk_menu_shell_append(GTK_MENU_SHELL(menu), gtk_separator_menu_item_new());

    GtkWidget *dict_item = gtk_menu_item_new_with_label("Toggle Hands-Free Dictation");
    g_signal_connect(
        dict_item,
        "activate",
        G_CALLBACK(on_tray_menu_item_activate),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION)
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), dict_item);

    gtk_menu_shell_append(GTK_MENU_SHELL(menu), gtk_separator_menu_item_new());

    g_desktop.tray_suppress_cb = true;
    GtkWidget *qwen_toggle_item = gtk_check_menu_item_new_with_label("Qwen SLM Polish");
    gtk_check_menu_item_set_active(
        GTK_CHECK_MENU_ITEM(qwen_toggle_item),
        qwen_mode_is_enabled_toggle(g_desktop.debug_state.qwen_mode_tag) ? TRUE : FALSE
    );
    g_signal_connect(
        qwen_toggle_item,
        "toggled",
        G_CALLBACK(on_tray_qwen_toggle_activate),
        NULL
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), qwen_toggle_item);
    g_desktop.tray_suppress_cb = false;

    char qwen_menu_buf[112];
    snprintf(
        qwen_menu_buf,
        sizeof(qwen_menu_buf),
        "Cycle Qwen Polish (%s · %s)",
        qwen_mode_short_label(g_desktop.debug_state.qwen_mode_tag),
        qwen_backend_short_label(g_desktop.debug_state.qwen_backend_tag)
    );
    GtkWidget *qwen_item = gtk_menu_item_new_with_label(qwen_menu_buf);
    g_signal_connect(
        qwen_item,
        "activate",
        G_CALLBACK(on_tray_menu_item_activate),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_CYCLE_QWEN)
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), qwen_item);

    GtkWidget *debug_item = gtk_menu_item_new_with_label("Open Debug Inspector…");
    g_signal_connect(
        debug_item,
        "activate",
        G_CALLBACK(on_tray_menu_item_activate),
        GUINT_TO_POINTER(VF_LINUX_TRAY_ACTION_OPEN_DEBUG)
    );
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), debug_item);

    g_desktop.tray_menu = menu;
    g_desktop.tray_popup_x = popup_x;
    g_desktop.tray_popup_y = popup_y;
    gtk_widget_show_all(menu);

    /* StatusNotifierItem delivers click coordinates over D-Bus with no GdkEvent; gtk_menu_popup positions without requiring one. */
    gtk_menu_popup(
        GTK_MENU(menu),
        NULL,
        NULL,
        position_sni_tray_menu,
        NULL,
        0,
        GDK_CURRENT_TIME
    );
}

static void sni_handle_method_call(
    GDBusConnection *connection,
    const gchar *sender,
    const gchar *object_path,
    const gchar *interface_name,
    const gchar *method_name,
    GVariant *parameters,
    GDBusMethodInvocation *invocation,
    gpointer user_data
) {
    (void)connection;
    (void)sender;
    (void)object_path;
    (void)interface_name;
    (void)user_data;

    gint px = 0;
    gint py = 0;
    if (parameters && g_variant_is_of_type(parameters, G_VARIANT_TYPE("(ii)"))) {
        g_variant_get(parameters, "(ii)", &px, &py);
    }
    g_dbus_method_invocation_return_value(invocation, NULL);

    if (method_name && (
        strcmp(method_name, "ContextMenu") == 0 ||
        strcmp(method_name, "SecondaryActivate") == 0 ||
        strcmp(method_name, "Activate") == 0)) {
        popup_sni_tray_menu(px, py);
    }
}

static GVariant *sni_handle_get_property(
    GDBusConnection *connection,
    const gchar *sender,
    const gchar *object_path,
    const gchar *interface_name,
    const gchar *property_name,
    GError **error,
    gpointer user_data
) {
    (void)connection;
    (void)sender;
    (void)object_path;
    (void)interface_name;
    (void)error;
    (void)user_data;

    if (g_strcmp0(property_name, "Category") == 0) {
        return g_variant_new_string("ApplicationStatus");
    }
    if (g_strcmp0(property_name, "Id") == 0) {
        return g_variant_new_string("voxflow");
    }
    if (g_strcmp0(property_name, "Title") == 0) {
        return g_variant_new_string(g_desktop.sni_title);
    }
    if (g_strcmp0(property_name, "Status") == 0) {
        return g_variant_new_string(g_desktop.sni_status);
    }
    if (g_strcmp0(property_name, "IconName") == 0) {
        return g_variant_new_string(g_desktop.sni_icon_name);
    }
    if (g_strcmp0(property_name, "ItemIsMenu") == 0) {
        return g_variant_new_boolean(FALSE);
    }
    return NULL;
}

static const GDBusInterfaceVTable g_sni_vtable = {
    sni_handle_method_call,
    sni_handle_get_property,
    NULL,
    {0}
};

static void init_status_notifier_tray(void) {
    snprintf(g_desktop.sni_icon_name, sizeof(g_desktop.sni_icon_name), "%s", "audio-input-microphone-symbolic");
    snprintf(g_desktop.sni_title, sizeof(g_desktop.sni_title), "%s", "VoxFlow Voice Input");
    snprintf(g_desktop.sni_status, sizeof(g_desktop.sni_status), "%s", "Passive");

    const char *bus_addr = getenv("DBUS_SESSION_BUS_ADDRESS");
    if (!bus_addr || bus_addr[0] == '\0') {
        return;
    }

    GError *err = NULL;
    g_desktop.sni_node_info = g_dbus_node_info_new_for_xml(VF_SNI_INTROSPECTION_XML, &err);
    if (!g_desktop.sni_node_info) {
        if (err) {
            g_error_free(err);
        }
        return;
    }

    g_desktop.dbus_conn = g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, &err);
    if (!g_desktop.dbus_conn) {
        if (err) {
            g_error_free(err);
        }
        g_dbus_node_info_unref(g_desktop.sni_node_info);
        g_desktop.sni_node_info = NULL;
        return;
    }

    g_desktop.sni_reg_id = g_dbus_connection_register_object(
        g_desktop.dbus_conn,
        "/StatusNotifierItem",
        g_desktop.sni_node_info->interfaces[0],
        &g_sni_vtable,
        NULL,
        NULL,
        &err
    );
    if (err) {
        g_error_free(err);
        return;
    }

    char bus_name[96];
    snprintf(bus_name, sizeof(bus_name), "org.kde.StatusNotifierItem-%d-1", (int)getpid());
    g_desktop.sni_bus_owner_id = g_bus_own_name_on_connection(
        g_desktop.dbus_conn,
        bus_name,
        G_BUS_NAME_OWNER_FLAGS_NONE,
        NULL,
        NULL,
        NULL,
        NULL
    );

    GVariant *reply = g_dbus_connection_call_sync(
        g_desktop.dbus_conn,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "RegisterStatusNotifierItem",
        g_variant_new("(s)", bus_name),
        NULL,
        G_DBUS_CALL_FLAGS_NONE,
        150,
        NULL,
        NULL
    );
    if (reply) {
        g_variant_unref(reply);
    }
}

static void update_status_notifier_tray(const VfHudSnapshot *snap) {
    const char *new_icon = "audio-input-microphone-symbolic";
    const char *new_status = "Passive";
    const char *new_title = "VoxFlow Idle";

    if (snap->visible) {
        new_status = "Active";
        if (snap->signal_tag == VF_SIGNAL_POLISH_CERULEAN) {
            new_icon = "system-run-symbolic";
            new_title = "VoxFlow Polishing";
        } else if (snap->signal_tag == VF_SIGNAL_LATCHED_AMBER) {
            new_icon = "microphone-sensitivity-high-symbolic";
            new_title = "VoxFlow Latched";
        } else {
            new_icon = "media-record-symbolic";
            new_title = "VoxFlow Listening";
        }
    }

    bool icon_changed = strcmp(g_desktop.sni_icon_name, new_icon) != 0;
    bool status_changed = strcmp(g_desktop.sni_status, new_status) != 0;
    bool title_changed = strcmp(g_desktop.sni_title, new_title) != 0;

    snprintf(g_desktop.sni_icon_name, sizeof(g_desktop.sni_icon_name), "%s", new_icon);
    snprintf(g_desktop.sni_status, sizeof(g_desktop.sni_status), "%s", new_status);
    snprintf(g_desktop.sni_title, sizeof(g_desktop.sni_title), "%s", new_title);

    if (!g_desktop.dbus_conn || g_desktop.sni_reg_id == 0) {
        return;
    }

    if (icon_changed) {
        g_dbus_connection_emit_signal(
            g_desktop.dbus_conn,
            NULL,
            "/StatusNotifierItem",
            "org.kde.StatusNotifierItem",
            "NewIcon",
            NULL,
            NULL
        );
    }
    if (title_changed) {
        g_dbus_connection_emit_signal(
            g_desktop.dbus_conn,
            NULL,
            "/StatusNotifierItem",
            "org.kde.StatusNotifierItem",
            "NewTitle",
            NULL,
            NULL
        );
    }
    if (status_changed) {
        g_dbus_connection_emit_signal(
            g_desktop.dbus_conn,
            NULL,
            "/StatusNotifierItem",
            "org.kde.StatusNotifierItem",
            "NewStatus",
            g_variant_new("(s)", g_desktop.sni_status),
            NULL
        );
    }
}

static void detect_accessibility_and_theme(void) {
    const char *theme_env = getenv("VOXFLOW_HUD_THEME");
    if (theme_env && str_contains_ascii_ci(theme_env, "light")) {
        g_desktop.light_theme = true;
    } else {
        g_desktop.light_theme = false;
    }

    const char *red_trans = getenv("VOXFLOW_REDUCED_TRANSPARENCY");
    g_desktop.reduced_transparency = red_trans && (strcmp(red_trans, "1") == 0 || str_contains_ascii_ci(red_trans, "true"));

    const char *hc_env = getenv("VOXFLOW_HIGH_CONTRAST");
    g_desktop.high_contrast = hc_env && (strcmp(hc_env, "1") == 0 || str_contains_ascii_ci(hc_env, "true"));

    GtkSettings *settings = gtk_settings_get_default();
    if (settings && !theme_env) {
        gchar *theme_name = NULL;
        gboolean prefer_dark = TRUE;
        g_object_get(
            settings,
            "gtk-theme-name",
            &theme_name,
            "gtk-application-prefer-dark-theme",
            &prefer_dark,
            NULL
        );
        if (theme_name) {
            if (str_contains_ascii_ci(theme_name, "highcontrast")) {
                g_desktop.high_contrast = true;
            }
            g_free(theme_name);
        }
        (void)prefer_dark;
    }
}

static void wl_shm_slot_destroy(VfWaylandShmSlot *slot) {
    if (!slot) {
        return;
    }
    if (slot->buffer) {
        wl_buffer_destroy(slot->buffer);
        slot->buffer = NULL;
    }
    if (slot->data && slot->byte_len > 0) {
        munmap(slot->data, slot->byte_len);
    }
    memset(slot, 0, sizeof(*slot));
}

static void on_wl_buffer_release(void *data, struct wl_buffer *wl_buffer) {
    (void)wl_buffer;
    VfWaylandShmSlot *slot = (VfWaylandShmSlot *)data;
    if (slot) {
        slot->busy = false;
    }
}

static const struct wl_buffer_listener g_wl_buffer_listener = {
    .release = on_wl_buffer_release,
};

static bool wl_shm_slot_ensure(VfWaylandShmSlot *slot, uint16_t w, uint16_t h) {
    if (slot->buffer && slot->width == w && slot->height == h && slot->data) {
        return true;
    }
    wl_shm_slot_destroy(slot);
    if (!g_desktop.wl_shm || w == 0 || h == 0) {
        return false;
    }

    size_t stride = (size_t)w * 4u;
    size_t size = stride * (size_t)h;
    int fd = memfd_create("voxflow-hud-shm", MFD_CLOEXEC);
    if (fd < 0) {
        return false;
    }
    if (ftruncate(fd, (off_t)size) < 0) {
        close(fd);
        return false;
    }
    void *map = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (map == MAP_FAILED) {
        close(fd);
        return false;
    }

    struct wl_shm_pool *pool = wl_shm_create_pool(g_desktop.wl_shm, fd, (int32_t)size);
    close(fd);
    if (!pool) {
        munmap(map, size);
        return false;
    }

    struct wl_buffer *buf = wl_shm_pool_create_buffer(
        pool,
        0,
        (int32_t)w,
        (int32_t)h,
        (int32_t)stride,
        WL_SHM_FORMAT_ARGB8888
    );
    wl_shm_pool_destroy(pool);
    if (!buf) {
        munmap(map, size);
        return false;
    }

    slot->buffer = buf;
    slot->data = map;
    slot->byte_len = size;
    slot->width = w;
    slot->height = h;
    slot->busy = false;
    wl_buffer_add_listener(buf, &g_wl_buffer_listener, slot);
    return true;
}

static void on_wl_layer_surface_configure(
    void *data,
    struct zwlr_layer_surface_v1 *surface,
    uint32_t serial,
    uint32_t width,
    uint32_t height
) {
    (void)data;
    (void)width;
    (void)height;
    zwlr_layer_surface_v1_ack_configure(surface, serial);
    g_desktop.wl_last_serial = serial;
    g_desktop.wl_configured = true;
}

static void on_wl_layer_surface_closed(void *data, struct zwlr_layer_surface_v1 *surface) {
    (void)data;
    (void)surface;
    g_desktop.wl_closed = true;
}

static const struct zwlr_layer_surface_v1_listener g_wl_layer_surface_listener = {
    .configure = on_wl_layer_surface_configure,
    .closed = on_wl_layer_surface_closed,
};

static void wl_unmap_layer_surface(void) {
    for (int i = 0; i < 2; ++i) {
        wl_shm_slot_destroy(&g_desktop.wl_slots[i]);
    }
    if (g_desktop.wl_layer_surf) {
        zwlr_layer_surface_v1_destroy(g_desktop.wl_layer_surf);
        g_desktop.wl_layer_surf = NULL;
    }
    if (g_desktop.wl_surf) {
        wl_surface_destroy(g_desktop.wl_surf);
        g_desktop.wl_surf = NULL;
    }
    g_desktop.wl_configured = false;
    g_desktop.wl_closed = false;
    g_desktop.applied_w = 0;
    g_desktop.applied_h = 0;
    if (g_desktop.wl_dpy) {
        wl_display_flush(g_desktop.wl_dpy);
    }
}

static void wl_teardown_connection(void) {
    wl_unmap_layer_surface();
    if (g_desktop.wl_layer_shell) {
        zwlr_layer_shell_v1_destroy_safe(g_desktop.wl_layer_shell);
        g_desktop.wl_layer_shell = NULL;
    }
    if (g_desktop.wl_shm) {
        wl_shm_destroy(g_desktop.wl_shm);
        g_desktop.wl_shm = NULL;
    }
    if (g_desktop.wl_comp) {
        wl_compositor_destroy(g_desktop.wl_comp);
        g_desktop.wl_comp = NULL;
    }
    if (g_desktop.wl_reg) {
        wl_registry_destroy(g_desktop.wl_reg);
        g_desktop.wl_reg = NULL;
    }
    if (g_desktop.wl_dpy) {
        wl_display_disconnect(g_desktop.wl_dpy);
        g_desktop.wl_dpy = NULL;
    }
}

static void on_wl_registry_global(
    void *data,
    struct wl_registry *registry,
    uint32_t name,
    const char *interface,
    uint32_t version
) {
    (void)data;
    if (strcmp(interface, wl_compositor_interface.name) == 0) {
        uint32_t v = version < 4u ? version : 4u;
        g_desktop.wl_comp = (struct wl_compositor *)wl_registry_bind(
            registry, name, &wl_compositor_interface, v
        );
    } else if (strcmp(interface, wl_shm_interface.name) == 0) {
        g_desktop.wl_shm = (struct wl_shm *)wl_registry_bind(
            registry, name, &wl_shm_interface, 1u
        );
    } else if (strcmp(interface, zwlr_layer_shell_v1_interface.name) == 0) {
        uint32_t v = version < 4u ? version : 4u;
        g_desktop.wl_layer_shell = (struct zwlr_layer_shell_v1 *)wl_registry_bind(
            registry, name, &zwlr_layer_shell_v1_interface, v
        );
    }
}

static void on_wl_registry_global_remove(void *data, struct wl_registry *registry, uint32_t name) {
    (void)data;
    (void)registry;
    (void)name;
}

static const struct wl_registry_listener g_wl_registry_listener = {
    .global = on_wl_registry_global,
    .global_remove = on_wl_registry_global_remove,
};

static void wl_pump_nonblocking(void) {
    if (!g_desktop.wl_dpy) {
        return;
    }
    while (wl_display_prepare_read(g_desktop.wl_dpy) != 0) {
        if (wl_display_dispatch_pending(g_desktop.wl_dpy) < 0) {
            return;
        }
    }
    wl_display_flush(g_desktop.wl_dpy);

    struct pollfd pfd;
    pfd.fd = wl_display_get_fd(g_desktop.wl_dpy);
    pfd.events = POLLIN;
    pfd.revents = 0;
    if (poll(&pfd, 1, 0) > 0 && (pfd.revents & POLLIN) != 0) {
        wl_display_read_events(g_desktop.wl_dpy);
        wl_display_dispatch_pending(g_desktop.wl_dpy);
    } else {
        wl_display_cancel_read(g_desktop.wl_dpy);
    }
}

static bool wl_apply_layer_hud(uint16_t target_w, uint16_t target_h) {
    if (!g_desktop.wl_dpy || !g_desktop.wl_comp || !g_desktop.wl_shm || !g_desktop.wl_layer_shell) {
        return false;
    }
    if (g_desktop.wl_closed) {
        wl_unmap_layer_surface();
    }

    if (!g_desktop.wl_surf) {
        g_desktop.wl_surf = wl_compositor_create_surface(g_desktop.wl_comp);
        if (!g_desktop.wl_surf) {
            return false;
        }
        struct wl_region *empty_input = wl_compositor_create_region(g_desktop.wl_comp);
        if (empty_input) {
            wl_surface_set_input_region(g_desktop.wl_surf, empty_input);
            wl_region_destroy(empty_input);
        }

        g_desktop.wl_layer_surf = zwlr_layer_shell_v1_get_layer_surface(
            g_desktop.wl_layer_shell,
            g_desktop.wl_surf,
            NULL,
            ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY,
            "voxflow-hud"
        );
        if (!g_desktop.wl_layer_surf) {
            wl_surface_destroy(g_desktop.wl_surf);
            g_desktop.wl_surf = NULL;
            return false;
        }
        zwlr_layer_surface_v1_set_size(g_desktop.wl_layer_surf, target_w, target_h);
        zwlr_layer_surface_v1_set_anchor(g_desktop.wl_layer_surf, ZWLR_LAYER_SURFACE_V1_ANCHOR_BOTTOM);
        zwlr_layer_surface_v1_set_margin(g_desktop.wl_layer_surf, 0, 0, 36, 0);
        zwlr_layer_surface_v1_set_exclusive_zone(g_desktop.wl_layer_surf, 0);
        zwlr_layer_surface_v1_set_keyboard_interactivity(
            g_desktop.wl_layer_surf,
            ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE
        );
        zwlr_layer_surface_v1_add_listener(
            g_desktop.wl_layer_surf,
            &g_wl_layer_surface_listener,
            NULL
        );
        g_desktop.wl_configured = false;
        g_desktop.applied_w = target_w;
        g_desktop.applied_h = target_h;
        wl_surface_commit(g_desktop.wl_surf);
        wl_display_roundtrip(g_desktop.wl_dpy);
    } else if (target_w != g_desktop.applied_w || target_h != g_desktop.applied_h) {
        g_desktop.applied_w = target_w;
        g_desktop.applied_h = target_h;
        zwlr_layer_surface_v1_set_size(g_desktop.wl_layer_surf, target_w, target_h);
        wl_surface_commit(g_desktop.wl_surf);
        wl_display_roundtrip(g_desktop.wl_dpy);
    }

    if (!g_desktop.wl_configured) {
        wl_display_roundtrip(g_desktop.wl_dpy);
    }
    if (!g_desktop.wl_configured) {
        return false;
    }

    VfWaylandShmSlot *slot = &g_desktop.wl_slots[0];
    if (slot->busy && !g_desktop.wl_slots[1].busy) {
        slot = &g_desktop.wl_slots[1];
    }
    if (!wl_shm_slot_ensure(slot, target_w, target_h)) {
        return false;
    }

    memset(slot->data, 0, slot->byte_len);
    cairo_surface_t *surf = cairo_image_surface_create_for_data(
        (unsigned char *)slot->data,
        CAIRO_FORMAT_ARGB32,
        (int)target_w,
        (int)target_h,
        (int)target_w * 4
    );
    cairo_t *cr = cairo_create(surf);
    render_capsule_cairo(cr, (int)target_w, (int)target_h);
    cairo_surface_flush(surf);
    cairo_destroy(cr);
    cairo_surface_destroy(surf);

    slot->busy = true;
    wl_surface_attach(g_desktop.wl_surf, slot->buffer, 0, 0);
    wl_surface_damage(g_desktop.wl_surf, 0, 0, INT_MAX, INT_MAX);
    wl_surface_commit(g_desktop.wl_surf);
    wl_display_flush(g_desktop.wl_dpy);
    return true;
}

static const char *probe_runtime_wayland_socket(char *out_buf, size_t cap) {
    const char *xdg_rt = getenv("XDG_RUNTIME_DIR");
    if (!xdg_rt || xdg_rt[0] == '\0') {
        return NULL;
    }
    const char *candidates[] = { "wayland-1", "wayland-0" };
    for (size_t i = 0; i < 2; ++i) {
        char full[512];
        snprintf(full, sizeof(full), "%s/%s", xdg_rt, candidates[i]);
        struct stat st;
        if (stat(full, &st) == 0 && S_ISSOCK(st.st_mode)) {
            snprintf(out_buf, cap, "%s", candidates[i]);
            return out_buf;
        }
    }
    return NULL;
}

int32_t vf_linux_desktop_init(uint32_t *out_backend_tag) {
    if (g_desktop.initialized) {
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }

    memset(&g_desktop, 0, sizeof(g_desktop));
    g_desktop.bean_battery_pct = -1;
    snprintf(g_desktop.bean_status_utf8, sizeof(g_desktop.bean_status_utf8), "%s", "Not paired");
    init_status_notifier_tray();

    char probed_wl[64] = {0};
    const char *wl_env = getenv("WAYLAND_DISPLAY");
    const char *x11_env = getenv("DISPLAY");

    if ((!wl_env || wl_env[0] == '\0') && (!x11_env || x11_env[0] == '\0')) {
        wl_env = probe_runtime_wayland_socket(probed_wl, sizeof(probed_wl));
        if (wl_env) {
            setenv("WAYLAND_DISPLAY", wl_env, 0);
        }
    }

    if ((!wl_env || wl_env[0] == '\0') && (!x11_env || x11_env[0] == '\0')) {
        g_desktop.initialized = true;
        g_desktop.backend_tag = VF_LINUX_HUD_NONE;
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }

    if (wl_env && wl_env[0] != '\0') {
        detect_accessibility_and_theme();
        g_desktop.wl_dpy = wl_display_connect(wl_env);
        if (g_desktop.wl_dpy) {
            g_desktop.wl_reg = wl_display_get_registry(g_desktop.wl_dpy);
            if (g_desktop.wl_reg) {
                wl_registry_add_listener(g_desktop.wl_reg, &g_wl_registry_listener, NULL);
                wl_display_roundtrip(g_desktop.wl_dpy);
            }
            bool layer_ok = (g_desktop.wl_comp != NULL) &&
                            (g_desktop.wl_shm != NULL) &&
                            (g_desktop.wl_layer_shell != NULL);
            g_desktop.backend_tag = vf_linux_classify_hud_backend(
                wl_env,
                x11_env,
                layer_ok
            );
            if (g_desktop.backend_tag != VF_LINUX_HUD_WAYLAND_LAYER_SHELL) {
                wl_teardown_connection();
            }
            g_desktop.initialized = true;
            if (out_backend_tag) {
                *out_backend_tag = g_desktop.backend_tag;
            }
            return VF_OK;
        }
    }

    int argc = 0;
    char **argv = NULL;
    if (!gtk_init_check(&argc, &argv)) {
        g_desktop.initialized = true;
        g_desktop.backend_tag = VF_LINUX_HUD_NONE;
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }
    g_desktop.gtk_ready = true;

    detect_accessibility_and_theme();

    GdkDisplay *display = gdk_display_get_default();
    if (!display || !GDK_IS_X11_DISPLAY(display)) {
        g_desktop.initialized = true;
        g_desktop.backend_tag = VF_LINUX_HUD_NONE;
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }

    g_desktop.backend_tag = VF_LINUX_HUD_X11_OVERRIDE_REDIRECT;

    GtkWidget *win = gtk_window_new(GTK_WINDOW_POPUP);
    gtk_widget_set_app_paintable(win, TRUE);
    gtk_window_set_decorated(GTK_WINDOW(win), FALSE);
    gtk_window_set_resizable(GTK_WINDOW(win), FALSE);
    gtk_window_set_accept_focus(GTK_WINDOW(win), FALSE);
    gtk_window_set_focus_on_map(GTK_WINDOW(win), FALSE);
    gtk_window_set_skip_taskbar_hint(GTK_WINDOW(win), TRUE);
    gtk_window_set_skip_pager_hint(GTK_WINDOW(win), TRUE);
    gtk_window_set_keep_above(GTK_WINDOW(win), TRUE);
    gtk_window_set_type_hint(GTK_WINDOW(win), GDK_WINDOW_TYPE_HINT_NOTIFICATION);

    GdkScreen *screen = gtk_widget_get_screen(win);
    if (screen) {
        GdkVisual *rgba = gdk_screen_get_rgba_visual(screen);
        if (rgba) {
            gtk_widget_set_visual(win, rgba);
        }
    }

    GtkWidget *canvas = gtk_drawing_area_new();
    gtk_container_add(GTK_CONTAINER(win), canvas);
    g_signal_connect(canvas, "draw", G_CALLBACK(on_capsule_draw), NULL);
    g_signal_connect(win, "realize", G_CALLBACK(on_window_realize), NULL);

    g_desktop.window = win;
    g_desktop.canvas = canvas;
    g_desktop.applied_w = 176;
    g_desktop.applied_h = 40;
    gtk_widget_set_size_request(win, 176, 40);
    gtk_widget_set_size_request(canvas, 176, 40);
    gtk_widget_realize(win);
    apply_x11_non_activating_attributes(win);

    g_desktop.initialized = true;
    if (out_backend_tag) {
        *out_backend_tag = g_desktop.backend_tag;
    }
    return VF_OK;
}

int32_t vf_linux_desktop_apply_hud(const VfHudSnapshot *snapshot) {
    if (!snapshot) {
        return VF_ERR_INVALID_VALUE;
    }
    if (!g_desktop.initialized) {
        int32_t rc = vf_linux_desktop_init(NULL);
        if (rc != VF_OK) {
            return rc;
        }
    }

    g_desktop.snapshot = *snapshot;
    g_desktop.snapshot.can_take_focus = false;
    g_desktop.snapshot.elapsed_label[VF_HUD_LABEL_BUF_CAP - 1] = '\0';
    g_desktop.snapshot.badge_label[VF_HUD_LABEL_BUF_CAP - 1] = '\0';
    g_desktop.snapshot.ghost_utf8[VF_HUD_GHOST_BUF_CAP - 1] = '\0';

    update_status_notifier_tray(&g_desktop.snapshot);

    if (g_desktop.backend_tag == VF_LINUX_HUD_WAYLAND_LAYER_SHELL) {
        if (!snapshot->visible) {
            wl_unmap_layer_surface();
            vf_linux_desktop_pump_events();
            return VF_OK;
        }
        uint16_t wl_w = snapshot->width_pt > 0 ? snapshot->width_pt : 176;
        uint16_t wl_h = snapshot->height_pt > 0 ? snapshot->height_pt : 40;
        (void)wl_apply_layer_hud(wl_w, wl_h);
        vf_linux_desktop_pump_events();
        return VF_OK;
    }

    if (!g_desktop.window) {
        return VF_OK;
    }

    if (!snapshot->visible) {
        if (gtk_widget_get_visible(g_desktop.window)) {
            gtk_widget_hide(g_desktop.window);
        }
        vf_linux_desktop_pump_events();
        return VF_OK;
    }

    uint16_t target_w = snapshot->width_pt > 0 ? snapshot->width_pt : 176;
    uint16_t target_h = snapshot->height_pt > 0 ? snapshot->height_pt : 40;

    if (target_w != g_desktop.applied_w || target_h != g_desktop.applied_h) {
        g_desktop.applied_w = target_w;
        g_desktop.applied_h = target_h;
        gtk_widget_set_size_request(g_desktop.canvas, (gint)target_w, (gint)target_h);
        gtk_widget_set_size_request(g_desktop.window, (gint)target_w, (gint)target_h);
        gtk_window_resize(GTK_WINDOW(g_desktop.window), (gint)target_w, (gint)target_h);
    }

    if (!gtk_widget_get_visible(g_desktop.window)) {
        gtk_widget_show_all(g_desktop.window);
    }

    if (g_desktop.backend_tag == VF_LINUX_HUD_X11_OVERRIDE_REDIRECT) {
        apply_x11_non_activating_attributes(g_desktop.window);
        position_x11_capsule(GTK_WINDOW(g_desktop.window), target_w, target_h);
    }

    gtk_widget_queue_draw(g_desktop.canvas);
    vf_linux_desktop_pump_events();
    return VF_OK;
}

void vf_linux_desktop_pump_events(void) {
    wl_pump_nonblocking();
    GMainContext *ctx = g_main_context_default();
    if (!ctx) {
        return;
    }
    int guard = 0;
    while (g_main_context_pending(ctx) && guard < 64) {
        g_main_context_iteration(ctx, FALSE);
        ++guard;
    }
}

void vf_linux_desktop_set_bean_tray_state(
    uint32_t bean_phase_tag,
    bool hot_mic_standby,
    int32_t bean_battery_pct,
    const char *bean_status_utf8
) {
    g_desktop.bean_phase_tag = bean_phase_tag;
    g_desktop.bean_hot_mic_standby = hot_mic_standby;
    g_desktop.bean_battery_pct = bean_battery_pct;
    if (bean_status_utf8 && bean_status_utf8[0] != '\0') {
        snprintf(
            g_desktop.bean_status_utf8,
            sizeof(g_desktop.bean_status_utf8),
            "%s",
            bean_status_utf8
        );
    } else {
        snprintf(g_desktop.bean_status_utf8, sizeof(g_desktop.bean_status_utf8), "%s", "Not paired");
    }
}

uint32_t vf_linux_desktop_poll_tray_action(void) {
    if (g_desktop.tray_action_count == 0) {
        return VF_LINUX_TRAY_ACTION_NONE;
    }
    uint32_t action = g_desktop.tray_actions[g_desktop.tray_action_head];
    g_desktop.tray_action_head = (g_desktop.tray_action_head + 1u) % 32u;
    g_desktop.tray_action_count -= 1u;
    return action;
}

bool vf_linux_desktop_poll_inspector_command(VfLinuxDebugInspectorCommand *out_cmd) {
    if (!out_cmd || g_desktop.inspector_cmd_count == 0) {
        return false;
    }
    *out_cmd = g_desktop.inspector_cmds[g_desktop.inspector_cmd_head];
    g_desktop.inspector_cmd_head = (g_desktop.inspector_cmd_head + 1u) % 16u;
    g_desktop.inspector_cmd_count -= 1u;
    return true;
}

void vf_linux_desktop_shutdown(void) {
    if (!g_desktop.initialized) {
        return;
    }
    wl_teardown_connection();
    if (g_desktop.tray_menu) {
        gtk_widget_destroy(g_desktop.tray_menu);
        g_desktop.tray_menu = NULL;
    }
    if (g_desktop.debug_window) {
        gtk_widget_destroy(g_desktop.debug_window);
        g_desktop.debug_window = NULL;
        g_desktop.debug_list_store = NULL;
        g_desktop.debug_eval_list_store = NULL;
    }
    if (g_desktop.window) {
        gtk_widget_destroy(g_desktop.window);
        g_desktop.window = NULL;
        g_desktop.canvas = NULL;
    }
    if (g_desktop.sni_bus_owner_id != 0) {
        g_bus_unown_name(g_desktop.sni_bus_owner_id);
        g_desktop.sni_bus_owner_id = 0;
    }
    if (g_desktop.dbus_conn && g_desktop.sni_reg_id != 0) {
        g_dbus_connection_unregister_object(g_desktop.dbus_conn, g_desktop.sni_reg_id);
        g_desktop.sni_reg_id = 0;
    }
    if (g_desktop.dbus_conn) {
        g_object_unref(g_desktop.dbus_conn);
        g_desktop.dbus_conn = NULL;
    }
    if (g_desktop.sni_node_info) {
        g_dbus_node_info_unref(g_desktop.sni_node_info);
        g_desktop.sni_node_info = NULL;
    }
    vf_linux_desktop_pump_events();
    memset(&g_desktop, 0, sizeof(g_desktop));
}

int32_t vf_linux_x11_send_paste_shortcut(bool terminal_shift) {
    const char *disp_name = getenv("DISPLAY");
    if (!disp_name || disp_name[0] == '\0') {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    Display *dpy = XOpenDisplay(disp_name);
    if (!dpy) {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }

    int ev_base = 0;
    int err_base = 0;
    int maj = 0;
    int min = 0;
    if (!XTestQueryExtension(dpy, &ev_base, &err_base, &maj, &min)) {
        XCloseDisplay(dpy);
        return VF_ERR_INJECTION_REJECTED;
    }

    KeyCode ctrl = XKeysymToKeycode(dpy, XK_Control_L);
    KeyCode shift = XKeysymToKeycode(dpy, XK_Shift_L);
    KeyCode v_key = XKeysymToKeycode(dpy, XK_v);
    if (ctrl == 0 || v_key == 0) {
        XCloseDisplay(dpy);
        return VF_ERR_INJECTION_REJECTED;
    }

    XTestFakeKeyEvent(dpy, ctrl, True, CurrentTime);
    if (terminal_shift && shift != 0) {
        XTestFakeKeyEvent(dpy, shift, True, CurrentTime);
    }
    XTestFakeKeyEvent(dpy, v_key, True, CurrentTime);
    XTestFakeKeyEvent(dpy, v_key, False, CurrentTime);
    if (terminal_shift && shift != 0) {
        XTestFakeKeyEvent(dpy, shift, False, CurrentTime);
    }
    XTestFakeKeyEvent(dpy, ctrl, False, CurrentTime);
    XFlush(dpy);
    XCloseDisplay(dpy);
    return VF_OK;
}

static bool x11_window_has_atom_in_prop(Display *dpy, Window win, const char *prop_name, const char *want_atom_name) {
    Atom prop = XInternAtom(dpy, prop_name, False);
    Atom want = XInternAtom(dpy, want_atom_name, False);
    Atom actual_type = None;
    int actual_format = 0;
    unsigned long nitems = 0;
    unsigned long bytes_after = 0;
    unsigned char *data = NULL;

    int status = XGetWindowProperty(
        dpy,
        win,
        prop,
        0,
        32,
        False,
        XA_ATOM,
        &actual_type,
        &actual_format,
        &nitems,
        &bytes_after,
        &data
    );
    if (status != Success || !data) {
        return false;
    }

    bool found = false;
    if (actual_type == XA_ATOM && actual_format == 32) {
        const Atom *atoms = (const Atom *)data;
        for (unsigned long i = 0; i < nitems; ++i) {
            if (atoms[i] == want) {
                found = true;
                break;
            }
        }
    }
    XFree(data);
    return found;
}

static void sleep_short_ms(unsigned int ms) {
    struct timespec ts;
    ts.tv_sec = (time_t)(ms / 1000u);
    ts.tv_nsec = (long)(ms % 1000u) * 1000000L;
    nanosleep(&ts, NULL);
}

int32_t vf_linux_hud_self_test(VfLinuxHudSelfTestReport *out_report) {
    if (!out_report) {
        return VF_ERR_INVALID_VALUE;
    }
    memset(out_report, 0, sizeof(*out_report));

    out_report->mutter_guard_verified =
        (vf_linux_classify_hud_backend("wayland-0", ":0", false) ==
         VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND);
    out_report->wayland_layer_shell_guard_verified =
        (vf_linux_classify_hud_backend("wayland-1", NULL, true) ==
         VF_LINUX_HUD_WAYLAND_LAYER_SHELL);

    uint32_t backend = VF_LINUX_HUD_NONE;
    int32_t rc = vf_linux_desktop_init(&backend);
    if (rc != VF_OK) {
        return rc;
    }
    out_report->backend_tag = backend;

    if (backend != VF_LINUX_HUD_X11_OVERRIDE_REDIRECT || !g_desktop.window) {
        vf_linux_desktop_shutdown();
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }

    GdkWindow *gdk_win = gtk_widget_get_window(g_desktop.window);
    GdkDisplay *gdk_dpy = gdk_window_get_display(gdk_win);
    Display *dpy = GDK_DISPLAY_XDISPLAY(gdk_dpy);
    Window hud_xid = GDK_WINDOW_XID(gdk_win);
    Window root = DefaultRootWindow(dpy);

    Window editor_xid = XCreateSimpleWindow(dpy, root, 40, 40, 640, 480, 0, 0, 0);
    XMapWindow(dpy, editor_xid);
    XSync(dpy, False);
    sleep_short_ms(15);
    XSetInputFocus(dpy, editor_xid, RevertToParent, CurrentTime);
    XSync(dpy, False);

    Window focused = None;
    int revert_to = 0;
    XGetInputFocus(dpy, &focused, &revert_to);
    bool focus_ok = (focused == editor_xid);

    VfHudSnapshot snap;
    memset(&snap, 0, sizeof(snap));

    snap.visible = true;
    snap.can_take_focus = false;
    snap.state_tag = VF_STATE_CAPTURING;
    snap.trigger_mode = VF_TRIGGER_PUSH_TO_TALK;
    snap.geometry_tag = VF_HUD_COMPACT_176X40;
    snap.signal_tag = VF_SIGNAL_REC_VERMILION;
    snap.width_pt = 176;
    snap.height_pt = 40;
    snap.corner_radius_pt = 20;
    snprintf(snap.badge_label, sizeof(snap.badge_label), "%s", "Chat");
    snprintf(snap.elapsed_label, sizeof(snap.elapsed_label), "%s", "0:01");
    for (int i = 0; i < 9; ++i) {
        snap.bars[i] = 0.25f + 0.07f * (float)(i % 5);
    }
    vf_linux_desktop_apply_hud(&snap);
    XSync(dpy, False);
    sleep_short_ms(15);
    vf_linux_desktop_pump_events();

    XWindowAttributes xwa;
    memset(&xwa, 0, sizeof(xwa));
    XGetWindowAttributes(dpy, hud_xid, &xwa);
    out_report->override_redirect = (xwa.override_redirect == True);
    out_report->has_rgba_32bit_visual = (xwa.depth == 32);
    out_report->saw_176x40 = (xwa.map_state == IsViewable && xwa.width == 176 && xwa.height == 40);
    out_report->has_notification_type_atom =
        x11_window_has_atom_in_prop(dpy, hud_xid, "_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_NOTIFICATION");
    out_report->has_above_state_atom =
        x11_window_has_atom_in_prop(dpy, hud_xid, "_NET_WM_STATE", "_NET_WM_STATE_ABOVE");

    int shape_rects_count = -1;
    int shape_ordering = 0;
    XRectangle *rects = XShapeGetRectangles(dpy, hud_xid, ShapeInput, &shape_rects_count, &shape_ordering);
    if (rects) {
        XFree(rects);
    }
    out_report->input_shape_is_empty = (shape_rects_count == 0);

    XGetInputFocus(dpy, &focused, &revert_to);
    focus_ok = focus_ok && (focused == editor_xid);

    snap.trigger_mode = VF_TRIGGER_TOGGLE_TO_TALK;
    snap.geometry_tag = VF_HUD_LATCHED_212X40;
    snap.signal_tag = VF_SIGNAL_LATCHED_AMBER;
    snap.secure_lock = true;
    snap.width_pt = 212;
    snap.height_pt = 40;
    snprintf(snap.badge_label, sizeof(snap.badge_label), "%s", "CLI");
    snprintf(snap.elapsed_label, sizeof(snap.elapsed_label), "%s", "0:03");
    vf_linux_desktop_apply_hud(&snap);
    XSync(dpy, False);
    sleep_short_ms(15);
    vf_linux_desktop_pump_events();

    XGetWindowAttributes(dpy, hud_xid, &xwa);
    out_report->saw_212x40 = (xwa.map_state == IsViewable && xwa.width == 212 && xwa.height == 40);
    XGetInputFocus(dpy, &focused, &revert_to);
    focus_ok = focus_ok && (focused == editor_xid);

    snap.secure_lock = false;
    snap.geometry_tag = VF_HUD_GHOST_380X88;
    snap.signal_tag = VF_SIGNAL_REC_VERMILION;
    snap.width_pt = 380;
    snap.height_pt = 88;
    snap.ghost_has_top_fade = true;
    snap.ghost_visual_lines = 2;
    snprintf(snap.badge_label, sizeof(snap.badge_label), "%s", "Code");
    snprintf(snap.elapsed_label, sizeof(snap.elapsed_label), "%s", "0:09");
    snprintf(
        snap.ghost_utf8,
        sizeof(snap.ghost_utf8),
        "%s",
        "Checking kubernetes_cluster_autoscaler_max_node_provision_time and ncnn SenseVoice streaming"
    );
    snap.ghost_utf8_len = strlen(snap.ghost_utf8);
    vf_linux_desktop_apply_hud(&snap);
    XSync(dpy, False);
    sleep_short_ms(15);
    vf_linux_desktop_pump_events();

    XGetWindowAttributes(dpy, hud_xid, &xwa);
    out_report->saw_380x88 = (xwa.map_state == IsViewable && xwa.width == 380 && xwa.height == 88);
    XGetInputFocus(dpy, &focused, &revert_to);
    focus_ok = focus_ok && (focused == editor_xid);

    snap.state_tag = VF_STATE_POLISHING;
    snap.geometry_tag = VF_HUD_COMPACT_176X40;
    snap.signal_tag = VF_SIGNAL_POLISH_CERULEAN;
    snap.width_pt = 176;
    snap.height_pt = 40;
    snap.ghost_utf8[0] = '\0';
    snap.ghost_utf8_len = 0;
    vf_linux_desktop_apply_hud(&snap);
    XSync(dpy, False);
    sleep_short_ms(15);
    vf_linux_desktop_pump_events();

    XGetInputFocus(dpy, &focused, &revert_to);
    focus_ok = focus_ok && (focused == editor_xid);

    snap.visible = false;
    snap.state_tag = VF_STATE_IDLE;
    snap.signal_tag = VF_SIGNAL_HIDDEN;
    vf_linux_desktop_apply_hud(&snap);
    XSync(dpy, False);
    sleep_short_ms(15);
    vf_linux_desktop_pump_events();

    XGetWindowAttributes(dpy, hud_xid, &xwa);
    out_report->unmapped_on_idle = (xwa.map_state == IsUnmapped);
    XGetInputFocus(dpy, &focused, &revert_to);
    focus_ok = focus_ok && (focused == editor_xid);

    VfLinuxDebugInspectorState dbg_st;
    memset(&dbg_st, 0, sizeof(dbg_st));
    dbg_st.asr_model_tag = VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8;
    dbg_st.qwen_mode_tag = VF_QWEN_MODE_FORCE_ON;
    dbg_st.qwen_backend_tag = VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8;
    dbg_st.installed_asr_mask = (1u << VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8) |
                                (1u << VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL);
    dbg_st.installed_qwen_mask = (1u << VF_QWEN_BACKEND_NCNN_INT8) |
                                 (1u << VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8);
    dbg_st.bean_phase_tag = VF_BEAN_PHASE_READY_IDLE;
    dbg_st.bean_battery_pct = 95;
    dbg_st.case_battery_pct = 80;
    dbg_st.rms_dbfs = -22.5f;
    dbg_st.qwen_available = true;
    snprintf(dbg_st.version_utf8, sizeof(dbg_st.version_utf8), "%s", "VoxFlow v0.1.14");
    snprintf(dbg_st.hardware_utf8, sizeof(dbg_st.hardware_utf8), "%s", "SelfTest x86_64");
    snprintf(dbg_st.session_state_utf8, sizeof(dbg_st.session_state_utf8), "%s", "Idle");
    snprintf(dbg_st.audio_backend_utf8, sizeof(dbg_st.audio_backend_utf8), "%s", "closed_idle");
    snprintf(dbg_st.bean_mac_utf8, sizeof(dbg_st.bean_mac_utf8), "%s", "00:7F:1D:3E:9F:4F");
    snprintf(dbg_st.bean_firmware_utf8, sizeof(dbg_st.bean_firmware_utf8), "%s", "04.88");
    snprintf(dbg_st.bean_status_utf8, sizeof(dbg_st.bean_status_utf8), "%s", "Soundcore Work ready");

    VfLinuxDebugUtteranceRow dbg_row;
    memset(&dbg_row, 0, sizeof(dbg_row));
    dbg_row.utterance_id = 1;
    dbg_row.duration_ms = 1420;
    dbg_row.latency_ms = 64;
    dbg_row.source_tag = 1;
    dbg_row.asr_model_tag = VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8;
    dbg_row.qwen_mode_tag = VF_QWEN_MODE_FORCE_ON;
    dbg_row.qwen_backend_tag = VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8;
    dbg_row.polish_tier_tag = VF_POLISH_TIER_3_SLM;
    dbg_row.rms_dbfs = -21.4f;
    snprintf(dbg_row.app_profile_utf8, sizeof(dbg_row.app_profile_utf8), "%s", "org.telegram.desktop");
    snprintf(dbg_row.raw_utf8, sizeof(dbg_row.raw_utf8), "%s", "raw utterance");
    snprintf(dbg_row.polished_utf8, sizeof(dbg_row.polished_utf8), "%s", "Polished utterance.");
    snprintf(dbg_row.wav_path_utf8, sizeof(dbg_row.wav_path_utf8), "%s", "/tmp/utt-1-bean.wav");
    snprintf(dbg_row.expected_utf8, sizeof(dbg_row.expected_utf8), "%s", "Polished utterance.");
    dbg_row.eval_cell_count = 1u;
    dbg_row.eval_cells[0].total_weight_bytes = 233874624ULL;
    dbg_row.eval_cells[0].total_latency_ms = 64.2;
    dbg_row.eval_cells[0].accuracy_pct = 100.0;
    dbg_row.eval_cells[0].has_metrics = true;
    dbg_row.eval_cells[0].zero_edit = true;
    snprintf(
        dbg_row.eval_cells[0].pipeline_utf8,
        sizeof(dbg_row.eval_cells[0].pipeline_utf8),
        "%s",
        "SenseVoice-INT8 ncnn + FastPolish"
    );
    snprintf(
        dbg_row.eval_cells[0].transcript_utf8,
        sizeof(dbg_row.eval_cells[0].transcript_utf8),
        "%s",
        "Polished utterance."
    );

    vf_linux_desktop_sync_debug_inspector(&dbg_st, &dbg_row, 1u, true);
    XSync(dpy, False);
    XGetInputFocus(dpy, &focused, &revert_to);
    focus_ok = focus_ok && (focused == editor_xid) && (g_desktop.debug_window == NULL);
    out_report->focus_preserved_across_all_states = focus_ok;

    vf_linux_desktop_open_debug_inspector();
    XSync(dpy, False);
    sleep_short_ms(15);
    vf_linux_desktop_pump_events();
    bool debug_window_ok = (g_desktop.debug_window != NULL) &&
                           gtk_widget_get_visible(g_desktop.debug_window) &&
                           (g_desktop.debug_qwen_switch != NULL) &&
                           (gtk_switch_get_active(GTK_SWITCH(g_desktop.debug_qwen_switch)) == TRUE) &&
                           (gtk_combo_box_get_active(GTK_COMBO_BOX(g_desktop.debug_asr_combo)) == 1) &&
                           (gtk_combo_box_get_active(GTK_COMBO_BOX(g_desktop.debug_qwen_combo)) == 1) &&
                           (g_desktop.debug_qwen_backend_combo != NULL) &&
                           (gtk_combo_box_get_active(GTK_COMBO_BOX(g_desktop.debug_qwen_backend_combo)) == 2) &&
                           (g_desktop.debug_dl_asr_0_6b_btn != NULL) &&
                           gtk_widget_get_sensitive(g_desktop.debug_dl_asr_0_6b_btn) &&
                           (g_desktop.debug_dl_qwen_2b_btn != NULL) &&
                           !gtk_widget_get_sensitive(g_desktop.debug_dl_qwen_2b_btn) &&
                           (g_desktop.debug_run_eval_btn != NULL) &&
                           gtk_widget_get_sensitive(g_desktop.debug_run_eval_btn) &&
                           (g_desktop.debug_save_case_btn != NULL) &&
                           gtk_widget_get_sensitive(g_desktop.debug_save_case_btn) &&
                           (g_desktop.debug_upload_hf_btn != NULL) &&
                           gtk_widget_get_sensitive(g_desktop.debug_upload_hf_btn) &&
                           (g_desktop.debug_eval_list_store != NULL) &&
                           (gtk_tree_model_iter_n_children(GTK_TREE_MODEL(g_desktop.debug_eval_list_store), NULL) == 1);

    if (debug_window_ok) {
        gtk_button_clicked(GTK_BUTTON(g_desktop.debug_dl_asr_0_6b_btn));
        gtk_button_clicked(GTK_BUTTON(g_desktop.debug_run_eval_btn));
        gtk_button_clicked(GTK_BUTTON(g_desktop.debug_save_case_btn));
        vf_linux_desktop_pump_events();
        uint32_t dl_act = vf_linux_desktop_poll_tray_action();
        VfLinuxDebugInspectorCommand cmd_eval;
        VfLinuxDebugInspectorCommand cmd_save;
        bool got_eval = vf_linux_desktop_poll_inspector_command(&cmd_eval);
        bool got_save = vf_linux_desktop_poll_inspector_command(&cmd_save);
        debug_window_ok = debug_window_ok &&
                          (dl_act == VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_0_6B) &&
                          got_eval &&
                          (cmd_eval.cmd_tag == VF_LINUX_INSPECTOR_CMD_RUN_EVAL) &&
                          (cmd_eval.utterance_id == 1u) &&
                          (strcmp(cmd_eval.expected_utf8, "Polished utterance.") == 0) &&
                          got_save &&
                          (cmd_save.cmd_tag == VF_LINUX_INSPECTOR_CMD_SAVE_FEEDBACK) &&
                          (cmd_save.utterance_id == 1u);
    }
    if (g_desktop.debug_window) {
        gboolean hid = gtk_widget_hide_on_delete(g_desktop.debug_window);
        vf_linux_desktop_pump_events();
        debug_window_ok = debug_window_ok && (hid == TRUE) &&
                          !gtk_widget_get_visible(g_desktop.debug_window);
    }

    XDestroyWindow(dpy, editor_xid);
    XSync(dpy, False);
    vf_linux_desktop_shutdown();

    bool all_passed = out_report->override_redirect &&
                      out_report->has_rgba_32bit_visual &&
                      out_report->has_notification_type_atom &&
                      out_report->has_above_state_atom &&
                      out_report->input_shape_is_empty &&
                      out_report->focus_preserved_across_all_states &&
                      out_report->saw_176x40 &&
                      out_report->saw_212x40 &&
                      out_report->saw_380x88 &&
                      out_report->unmapped_on_idle &&
                      out_report->mutter_guard_verified &&
                      out_report->wayland_layer_shell_guard_verified &&
                      debug_window_ok;

    return all_passed ? VF_OK : VF_ERR_INVALID_VALUE;
}
