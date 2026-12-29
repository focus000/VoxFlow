#include "linux_desktop_bridge.h"

#include <ctype.h>
#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <cairo/cairo.h>
#include <gdk/gdk.h>
#include <gdk/gdkwayland.h>
#include <gdk/gdkx.h>
#include <gio/gio.h>
#include <gtk-layer-shell.h>
#include <gtk/gtk.h>
#include <pango/pangocairo.h>

#include <X11/XKBlib.h>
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

typedef struct VfDesktopState {
    bool initialized;
    uint32_t backend_tag;
    GtkWidget *window;
    GtkWidget *canvas;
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
    const char *xdg_current_desktop,
    bool layer_shell_supported
) {
    bool has_wayland = wayland_display && wayland_display[0] != '\0';
    bool has_x11 = x11_display && x11_display[0] != '\0';
    bool is_gnome = str_contains_ascii_ci(xdg_current_desktop, "gnome");

    if (has_wayland) {
        if (layer_shell_supported) {
            return VF_LINUX_HUD_WAYLAND_LAYER_SHELL;
        }
        /* GNOME Mutter lacks zwlr_layer_shell_v1; mapping xdg_toplevel steals editor focus (break-ui #13). */
        if (is_gnome || !has_x11) {
            return VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND;
        }
        return VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND;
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

static gboolean on_capsule_draw(GtkWidget *widget, cairo_t *cr, gpointer user_data) {
    (void)user_data;
    int alloc_w = gtk_widget_get_allocated_width(widget);
    int alloc_h = gtk_widget_get_allocated_height(widget);
    if (alloc_w <= 0 || alloc_h <= 0) {
        return FALSE;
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

    /* XFixes empty ShapeInput region passes 100% of pointer clicks through to the active window. */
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

static atomic_uint g_sni_toggle_requests = 0;
static atomic_uint g_sni_cancel_requests = 0;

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
    (void)parameters;
    (void)user_data;

    if (g_strcmp0(method_name, "Activate") == 0) {
        atomic_fetch_add_explicit(&g_sni_toggle_requests, 1u, memory_order_relaxed);
    } else if (g_strcmp0(method_name, "SecondaryActivate") == 0) {
        atomic_fetch_add_explicit(&g_sni_cancel_requests, 1u, memory_order_relaxed);
    }
    g_dbus_method_invocation_return_value(invocation, NULL);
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

int32_t vf_linux_desktop_init(uint32_t *out_backend_tag) {
    if (g_desktop.initialized) {
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }

    memset(&g_desktop, 0, sizeof(g_desktop));
    init_status_notifier_tray();

    const char *wl_env = getenv("WAYLAND_DISPLAY");
    const char *x11_env = getenv("DISPLAY");
    const char *desktop_env = getenv("XDG_CURRENT_DESKTOP");

    if ((!wl_env || wl_env[0] == '\0') && (!x11_env || x11_env[0] == '\0')) {
        g_desktop.initialized = true;
        g_desktop.backend_tag = VF_LINUX_HUD_NONE;
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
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

    detect_accessibility_and_theme();

    GdkDisplay *display = gdk_display_get_default();
    if (!display) {
        g_desktop.initialized = true;
        g_desktop.backend_tag = VF_LINUX_HUD_NONE;
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }

    if (GDK_IS_WAYLAND_DISPLAY(display)) {
        bool layer_ok = gtk_layer_is_supported() != FALSE;
        g_desktop.backend_tag = vf_linux_classify_hud_backend(
            wl_env ? wl_env : "wayland-0",
            x11_env,
            desktop_env,
            layer_ok
        );
    } else if (GDK_IS_X11_DISPLAY(display)) {
        g_desktop.backend_tag = VF_LINUX_HUD_X11_OVERRIDE_REDIRECT;
    } else {
        g_desktop.backend_tag = VF_LINUX_HUD_NONE;
    }

    if (g_desktop.backend_tag == VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND ||
        g_desktop.backend_tag == VF_LINUX_HUD_NONE) {
        g_desktop.initialized = true;
        if (out_backend_tag) {
            *out_backend_tag = g_desktop.backend_tag;
        }
        return VF_OK;
    }

    GtkWindowType win_type = (g_desktop.backend_tag == VF_LINUX_HUD_X11_OVERRIDE_REDIRECT)
        ? GTK_WINDOW_POPUP
        : GTK_WINDOW_TOPLEVEL;
    GtkWidget *win = gtk_window_new(win_type);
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

    if (g_desktop.backend_tag == VF_LINUX_HUD_WAYLAND_LAYER_SHELL) {
        /* zwlr_layer_shell_v1 KeyboardMode::None guarantees non-focusable Wayland overlay capsule. */
        gtk_layer_init_for_window(GTK_WINDOW(win));
        gtk_layer_set_namespace(GTK_WINDOW(win), "voxflow-hud");
        gtk_layer_set_layer(GTK_WINDOW(win), GTK_LAYER_SHELL_LAYER_OVERLAY);
        gtk_layer_set_keyboard_mode(GTK_WINDOW(win), GTK_LAYER_SHELL_KEYBOARD_MODE_NONE);
        gtk_layer_set_anchor(GTK_WINDOW(win), GTK_LAYER_SHELL_EDGE_BOTTOM, TRUE);
        gtk_layer_set_margin(GTK_WINDOW(win), GTK_LAYER_SHELL_EDGE_BOTTOM, 36);
        gtk_layer_set_exclusive_zone(GTK_WINDOW(win), 0);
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
    if (g_desktop.backend_tag == VF_LINUX_HUD_X11_OVERRIDE_REDIRECT) {
        apply_x11_non_activating_attributes(win);
    }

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
        if (g_desktop.backend_tag == VF_LINUX_HUD_WAYLAND_LAYER_SHELL) {
            /* gtk-layer-shell protocol rule requires resize(1, 1) after set_size_request to shrink/grow surface. */
            gtk_window_resize(GTK_WINDOW(g_desktop.window), 1, 1);
        } else {
            gtk_window_resize(GTK_WINDOW(g_desktop.window), (gint)target_w, (gint)target_h);
        }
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

uint32_t vf_linux_desktop_take_tray_toggle_requests(void) {
    return (uint32_t)atomic_exchange_explicit(&g_sni_toggle_requests, 0u, memory_order_relaxed);
}

uint32_t vf_linux_desktop_take_tray_cancel_requests(void) {
    return (uint32_t)atomic_exchange_explicit(&g_sni_cancel_requests, 0u, memory_order_relaxed);
}

void vf_linux_desktop_shutdown(void) {
    if (!g_desktop.initialized) {
        return;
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
    atomic_store_explicit(&g_sni_toggle_requests, 0u, memory_order_relaxed);
    atomic_store_explicit(&g_sni_cancel_requests, 0u, memory_order_relaxed);
    vf_linux_desktop_pump_events();
    memset(&g_desktop, 0, sizeof(g_desktop));
}

typedef struct VfX11HotkeyState {
    Display *dpy;
    KeyCode trigger_keycodes[2];
    unsigned int trigger_keycode_count;
    unsigned int trigger_base_mod;
    KeyCode escape_keycode;
    bool trigger_held;
    bool escape_grabbed;
    VfLinuxHotkeyStatus status;
} VfX11HotkeyState;

static VfX11HotkeyState g_x11 = {0};
static int g_x11_scoped_err = 0;

static int on_scoped_x11_error(Display *dpy, XErrorEvent *err) {
    (void)dpy;
    if (err && g_x11_scoped_err == 0) {
        g_x11_scoped_err = (int)err->error_code;
    }
    return 0;
}

static void normalize_shortcut_token(const char *raw, char *out, size_t cap) {
    if (cap == 0) {
        return;
    }
    out[0] = '\0';
    if (!raw) {
        return;
    }
    while (*raw != '\0' && isspace((unsigned char)*raw)) {
        ++raw;
    }
    size_t w = 0;
    for (size_t i = 0; raw[i] != '\0' && w + 1 < cap; ++i) {
        unsigned char c = (unsigned char)raw[i];
        if (isspace(c)) {
            continue;
        }
        if (c == '+' || c == '-') {
            out[w++] = '_';
        } else {
            out[w++] = (char)tolower(c);
        }
    }
    out[w] = '\0';
}

static bool resolve_x11_shortcut_spec(
    Display *dpy,
    const char *raw_spec,
    char *out_canonical,
    size_t canonical_cap,
    KeyCode out_keycodes[2],
    unsigned int *out_kc_count,
    unsigned int *out_base_mod,
    bool *out_disabled
) {
    out_keycodes[0] = 0;
    out_keycodes[1] = 0;
    *out_kc_count = 0;
    *out_base_mod = 0;
    *out_disabled = false;

    char norm[64];
    normalize_shortcut_token(raw_spec, norm, sizeof(norm));
    if (norm[0] == '\0' || strcmp(norm, "default") == 0 || strcmp(norm, "auto") == 0) {
        snprintf(norm, sizeof(norm), "%s", "f5");
    }

    if (strcmp(norm, "none") == 0 || strcmp(norm, "disabled") == 0 || strcmp(norm, "off") == 0) {
        snprintf(out_canonical, canonical_cap, "%s", "none");
        *out_disabled = true;
        return true;
    }

    if (norm[0] == 'f' && isdigit((unsigned char)norm[1])) {
        char *endp = NULL;
        long fn_num = strtol(norm + 1, &endp, 10);
        if (endp && *endp == '\0' && fn_num >= 1 && fn_num <= 20) {
            KeySym sym = XK_F1 + (KeySym)(fn_num - 1);
            KeyCode kc = XKeysymToKeycode(dpy, sym);
            if (kc != 0) {
                out_keycodes[0] = kc;
                *out_kc_count = 1;
                snprintf(out_canonical, canonical_cap, "f%ld", fn_num);
                return true;
            }
            return false;
        }
    }

    if (strcmp(norm, "right_alt") == 0 || strcmp(norm, "ralt") == 0 || strcmp(norm, "alt_r") == 0) {
        /* Physical Right Alt maps to XK_Alt_R on US XKB and XK_ISO_Level3_Shift on international XKB layouts. */
        KeyCode kc1 = XKeysymToKeycode(dpy, XK_Alt_R);
        KeyCode kc2 = XKeysymToKeycode(dpy, XK_ISO_Level3_Shift);
        unsigned int n = 0;
        if (kc1 != 0) {
            out_keycodes[n++] = kc1;
        }
        if (kc2 != 0 && kc2 != kc1) {
            out_keycodes[n++] = kc2;
        }
        if (n > 0) {
            *out_kc_count = n;
            snprintf(out_canonical, canonical_cap, "%s", "right_alt");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "iso_level3_shift") == 0 || strcmp(norm, "altgr") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_ISO_Level3_Shift);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            snprintf(out_canonical, canonical_cap, "%s", "iso_level3_shift");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "alt_space") == 0 || strcmp(norm, "option_space") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_space);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            *out_base_mod = Mod1Mask;
            snprintf(out_canonical, canonical_cap, "%s", "alt_space");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "ctrl_space") == 0 || strcmp(norm, "control_space") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_space);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            *out_base_mod = ControlMask;
            snprintf(out_canonical, canonical_cap, "%s", "ctrl_space");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "super_space") == 0 || strcmp(norm, "meta_space") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_space);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            *out_base_mod = Mod4Mask;
            snprintf(out_canonical, canonical_cap, "%s", "super_space");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "ctrl_shift_space") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_space);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            *out_base_mod = ControlMask | ShiftMask;
            snprintf(out_canonical, canonical_cap, "%s", "ctrl_shift_space");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "right_ctrl") == 0 || strcmp(norm, "rctrl") == 0 || strcmp(norm, "control_r") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_Control_R);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            snprintf(out_canonical, canonical_cap, "%s", "right_ctrl");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "pause") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_Pause);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            snprintf(out_canonical, canonical_cap, "%s", "pause");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "scroll_lock") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_Scroll_Lock);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            snprintf(out_canonical, canonical_cap, "%s", "scroll_lock");
            return true;
        }
        return false;
    }

    if (strcmp(norm, "insert") == 0) {
        KeyCode kc = XKeysymToKeycode(dpy, XK_Insert);
        if (kc != 0) {
            out_keycodes[0] = kc;
            *out_kc_count = 1;
            snprintf(out_canonical, canonical_cap, "%s", "insert");
            return true;
        }
        return false;
    }

    if (raw_spec && raw_spec[0] != '\0') {
        KeySym custom_sym = XStringToKeysym(raw_spec);
        if (custom_sym != NoSymbol) {
            KeyCode kc = XKeysymToKeycode(dpy, custom_sym);
            if (kc != 0) {
                out_keycodes[0] = kc;
                *out_kc_count = 1;
                snprintf(out_canonical, canonical_cap, "%s", norm);
                return true;
            }
        }
    }

    return false;
}

static void ungrab_keycodes_across_lock_masks(
    Display *dpy,
    Window root,
    const KeyCode *keycodes,
    unsigned int kc_count,
    unsigned int base_mod
) {
    const unsigned int lock_masks[4] = {
        0u,
        (unsigned int)LockMask,
        (unsigned int)Mod2Mask,
        (unsigned int)(LockMask | Mod2Mask)
    };
    XErrorHandler prev = XSetErrorHandler(on_scoped_x11_error);
    for (unsigned int i = 0; i < kc_count; ++i) {
        if (keycodes[i] == 0) {
            continue;
        }
        for (size_t m = 0; m < 4; ++m) {
            XUngrabKey(dpy, (int)keycodes[i], base_mod | lock_masks[m], root);
        }
    }
    XSync(dpy, False);
    XSetErrorHandler(prev);
}

static int grab_keycodes_across_lock_masks(
    Display *dpy,
    Window root,
    const KeyCode *keycodes,
    unsigned int kc_count,
    unsigned int base_mod
) {
    /* X11 passive grabs match exact modifier bitmasks; grab all 4 CapsLock (LockMask) x NumLock (Mod2Mask) combinations. */
    const unsigned int lock_masks[4] = {
        0u,
        (unsigned int)LockMask,
        (unsigned int)Mod2Mask,
        (unsigned int)(LockMask | Mod2Mask)
    };
    g_x11_scoped_err = 0;
    XErrorHandler prev = XSetErrorHandler(on_scoped_x11_error);
    for (unsigned int i = 0; i < kc_count; ++i) {
        for (size_t m = 0; m < 4; ++m) {
            XGrabKey(
                dpy,
                (int)keycodes[i],
                base_mod | lock_masks[m],
                root,
                False,
                GrabModeAsync,
                GrabModeAsync
            );
        }
    }
    XSync(dpy, False);
    int captured = g_x11_scoped_err;
    XSetErrorHandler(prev);

    if (captured != 0) {
        ungrab_keycodes_across_lock_masks(dpy, root, keycodes, kc_count, base_mod);
    }
    return captured;
}

int32_t vf_linux_x11_hotkey_init(
    const char *preferred_shortcut,
    bool allow_fallback,
    VfLinuxHotkeyStatus *out_status
) {
    vf_linux_x11_hotkey_shutdown();

    const char *req_raw = (preferred_shortcut && preferred_shortcut[0] != '\0')
        ? preferred_shortcut
        : "f5";
    normalize_shortcut_token(
        req_raw,
        g_x11.status.requested_shortcut,
        sizeof(g_x11.status.requested_shortcut)
    );
    if (g_x11.status.requested_shortcut[0] == '\0') {
        snprintf(g_x11.status.requested_shortcut, sizeof(g_x11.status.requested_shortcut), "%s", "f5");
    }
    snprintf(g_x11.status.active_shortcut, sizeof(g_x11.status.active_shortcut), "%s", "none");

    const char *disp_env = getenv("DISPLAY");
    if (!disp_env || disp_env[0] == '\0') {
        snprintf(
            g_x11.status.error_detail,
            sizeof(g_x11.status.error_detail),
            "%s",
            "DISPLAY unset (no X11/XWayland server)"
        );
        if (out_status) {
            *out_status = g_x11.status;
        }
        return VF_OK;
    }

    Display *dpy = XOpenDisplay(disp_env);
    if (!dpy) {
        snprintf(
            g_x11.status.error_detail,
            sizeof(g_x11.status.error_detail),
            "XOpenDisplay('%s') failed",
            disp_env
        );
        if (out_status) {
            *out_status = g_x11.status;
        }
        return VF_OK;
    }

    g_x11.dpy = dpy;
    g_x11.status.display_connected = true;
    g_x11.escape_keycode = XKeysymToKeycode(dpy, XK_Escape);

    Bool detectable_supported = False;
    XkbSetDetectableAutoRepeat(dpy, True, &detectable_supported);

    Window root = DefaultRootWindow(dpy);
    KeyCode kcs[2] = {0, 0};
    unsigned int kc_count = 0;
    unsigned int base_mod = 0;
    bool disabled = false;
    char canonical[32] = {0};

    if (!resolve_x11_shortcut_spec(
            dpy,
            req_raw,
            canonical,
            sizeof(canonical),
            kcs,
            &kc_count,
            &base_mod,
            &disabled)) {
        snprintf(
            g_x11.status.error_detail,
            sizeof(g_x11.status.error_detail),
            "unmapped X11 shortcut '%s'",
            req_raw
        );
        if (out_status) {
            *out_status = g_x11.status;
        }
        return VF_OK;
    }

    if (disabled) {
        snprintf(g_x11.status.active_shortcut, sizeof(g_x11.status.active_shortcut), "%s", "none");
        snprintf(
            g_x11.status.error_detail,
            sizeof(g_x11.status.error_detail),
            "%s",
            "disabled via configuration"
        );
        if (out_status) {
            *out_status = g_x11.status;
        }
        return VF_OK;
    }

    int err_code = grab_keycodes_across_lock_masks(dpy, root, kcs, kc_count, base_mod);
    if (err_code == 0) {
        g_x11.trigger_keycodes[0] = kcs[0];
        g_x11.trigger_keycodes[1] = kcs[1];
        g_x11.trigger_keycode_count = kc_count;
        g_x11.trigger_base_mod = base_mod;
        g_x11.status.grab_succeeded = true;
        g_x11.status.used_fallback = false;
        snprintf(g_x11.status.active_shortcut, sizeof(g_x11.status.active_shortcut), "%s", canonical);
        g_x11.status.error_detail[0] = '\0';
        if (out_status) {
            *out_status = g_x11.status;
        }
        return VF_OK;
    }

    if (allow_fallback) {
        const char *fallbacks[4] = {"f5", "right_alt", "iso_level3_shift", "alt_space"};
        for (size_t i = 0; i < 4; ++i) {
            if (strcmp(fallbacks[i], canonical) == 0) {
                continue;
            }
            KeyCode fb_kcs[2] = {0, 0};
            unsigned int fb_count = 0;
            unsigned int fb_mod = 0;
            bool fb_disabled = false;
            char fb_canonical[32] = {0};
            if (!resolve_x11_shortcut_spec(
                    dpy,
                    fallbacks[i],
                    fb_canonical,
                    sizeof(fb_canonical),
                    fb_kcs,
                    &fb_count,
                    &fb_mod,
                    &fb_disabled) || fb_disabled) {
                continue;
            }
            int fb_err = grab_keycodes_across_lock_masks(dpy, root, fb_kcs, fb_count, fb_mod);
            if (fb_err == 0) {
                g_x11.trigger_keycodes[0] = fb_kcs[0];
                g_x11.trigger_keycodes[1] = fb_kcs[1];
                g_x11.trigger_keycode_count = fb_count;
                g_x11.trigger_base_mod = fb_mod;
                g_x11.status.grab_succeeded = true;
                g_x11.status.used_fallback = true;
                snprintf(
                    g_x11.status.active_shortcut,
                    sizeof(g_x11.status.active_shortcut),
                    "%s",
                    fb_canonical
                );
                snprintf(
                    g_x11.status.error_detail,
                    sizeof(g_x11.status.error_detail),
                    "primary '%s' conflicted (X11 error %d); fell back to '%s'",
                    canonical,
                    err_code,
                    fb_canonical
                );
                if (out_status) {
                    *out_status = g_x11.status;
                }
                return VF_OK;
            }
        }
    }

    if (err_code == BadAccess) {
        snprintf(
            g_x11.status.error_detail,
            sizeof(g_x11.status.error_detail),
            "BadAccess: X11 shortcut '%s' is already grabbed by another client",
            canonical
        );
    } else {
        snprintf(
            g_x11.status.error_detail,
            sizeof(g_x11.status.error_detail),
            "XGrabKey failed on '%s' with X11 error %d",
            canonical,
            err_code
        );
    }

    if (out_status) {
        *out_status = g_x11.status;
    }
    return VF_OK;
}

void vf_linux_x11_hotkey_get_status(VfLinuxHotkeyStatus *out_status) {
    if (!out_status) {
        return;
    }
    g_x11.status.escape_grabbed = g_x11.escape_grabbed;
    *out_status = g_x11.status;
}

int32_t vf_linux_x11_set_escape_grab(bool active) {
    if (!g_x11.dpy || g_x11.escape_keycode == 0) {
        g_x11.escape_grabbed = false;
        g_x11.status.escape_grabbed = false;
        return VF_OK;
    }
    if (g_x11.escape_grabbed == active) {
        return VF_OK;
    }

    Window root = DefaultRootWindow(g_x11.dpy);
    KeyCode esc_arr[1] = {g_x11.escape_keycode};
    if (active) {
        int err = grab_keycodes_across_lock_masks(g_x11.dpy, root, esc_arr, 1, 0u);
        g_x11.escape_grabbed = (err == 0);
    } else {
        ungrab_keycodes_across_lock_masks(g_x11.dpy, root, esc_arr, 1, 0u);
        g_x11.escape_grabbed = false;
    }
    g_x11.status.escape_grabbed = g_x11.escape_grabbed;
    return VF_OK;
}

static bool is_grabbed_trigger_keycode(KeyCode kc) {
    for (unsigned int i = 0; i < g_x11.trigger_keycode_count; ++i) {
        if (g_x11.trigger_keycodes[i] != 0 && g_x11.trigger_keycodes[i] == kc) {
            return true;
        }
    }
    return false;
}

bool vf_linux_x11_poll_hotkey_event(VfLinuxHotkeyEvent *out_event) {
    if (!out_event) {
        return false;
    }
    out_event->kind = VF_LINUX_HOTKEY_EVENT_NONE;
    out_event->x11_time_ms = 0;

    if (!g_x11.dpy) {
        return false;
    }

    while (XPending(g_x11.dpy) > 0) {
        XEvent ev;
        XNextEvent(g_x11.dpy, &ev);

        if (ev.type == KeyPress) {
            KeyCode kc = (KeyCode)ev.xkey.keycode;
            if (g_x11.escape_grabbed && kc == g_x11.escape_keycode) {
                g_x11.trigger_held = false;
                out_event->kind = VF_LINUX_HOTKEY_EVENT_ESCAPE;
                out_event->x11_time_ms = (uint64_t)ev.xkey.time;
                return true;
            }
            if (g_x11.status.grab_succeeded && is_grabbed_trigger_keycode(kc)) {
                if (g_x11.trigger_held) {
                    continue;
                }
                g_x11.trigger_held = true;
                out_event->kind = VF_LINUX_HOTKEY_EVENT_TRIGGER_DOWN;
                out_event->x11_time_ms = (uint64_t)ev.xkey.time;
                return true;
            }
        } else if (ev.type == KeyRelease) {
            KeyCode kc = (KeyCode)ev.xkey.keycode;
            if (g_x11.status.grab_succeeded && is_grabbed_trigger_keycode(kc)) {
                /* X11 auto-repeat emits paired KeyRelease + KeyPress with identical keycode and server timestamp. */
                if (XEventsQueued(g_x11.dpy, QueuedAfterFlush) > 0) {
                    XEvent next_ev;
                    XPeekEvent(g_x11.dpy, &next_ev);
                    if (next_ev.type == KeyPress &&
                        next_ev.xkey.keycode == ev.xkey.keycode &&
                        next_ev.xkey.time >= ev.xkey.time &&
                        (next_ev.xkey.time - ev.xkey.time) <= 2UL) {
                        XNextEvent(g_x11.dpy, &next_ev);
                        continue;
                    }
                }
                if (!g_x11.trigger_held) {
                    continue;
                }
                g_x11.trigger_held = false;
                out_event->kind = VF_LINUX_HOTKEY_EVENT_TRIGGER_UP;
                out_event->x11_time_ms = (uint64_t)ev.xkey.time;
                return true;
            }
        }
    }

    return false;
}

void vf_linux_x11_hotkey_shutdown(void) {
    if (g_x11.dpy) {
        Window root = DefaultRootWindow(g_x11.dpy);
        if (g_x11.escape_grabbed && g_x11.escape_keycode != 0) {
            KeyCode esc_arr[1] = {g_x11.escape_keycode};
            ungrab_keycodes_across_lock_masks(g_x11.dpy, root, esc_arr, 1, 0u);
        }
        if (g_x11.status.grab_succeeded && g_x11.trigger_keycode_count > 0) {
            ungrab_keycodes_across_lock_masks(
                g_x11.dpy,
                root,
                g_x11.trigger_keycodes,
                g_x11.trigger_keycode_count,
                g_x11.trigger_base_mod
            );
        }
        XCloseDisplay(g_x11.dpy);
    }
    memset(&g_x11, 0, sizeof(g_x11));
}

static void read_x11_utf8_or_string_prop(
    Display *dpy,
    Window win,
    Atom prop,
    Atom utf8_atom,
    char *out_buf,
    size_t cap
) {
    if (cap == 0 || out_buf[0] != '\0') {
        return;
    }
    Atom actual_type = None;
    int actual_format = 0;
    unsigned long nitems = 0;
    unsigned long bytes_after = 0;
    unsigned char *data = NULL;
    int rc = XGetWindowProperty(
        dpy,
        win,
        prop,
        0,
        256,
        False,
        AnyPropertyType,
        &actual_type,
        &actual_format,
        &nitems,
        &bytes_after,
        &data
    );
    if (rc != Success || !data) {
        return;
    }
    if (actual_format == 8 && nitems > 0 && (actual_type == utf8_atom || actual_type == XA_STRING)) {
        size_t copy_len = (size_t)nitems < (cap - 1) ? (size_t)nitems : (cap - 1);
        memcpy(out_buf, data, copy_len);
        out_buf[copy_len] = '\0';
    }
    XFree(data);
}

int32_t vf_linux_x11_query_active_window(VfLinuxX11WindowContext *out_ctx) {
    if (!out_ctx) {
        return VF_ERR_INVALID_VALUE;
    }
    memset(out_ctx, 0, sizeof(*out_ctx));

    Display *dpy = g_x11.dpy;
    bool close_after = false;
    if (!dpy) {
        const char *disp_env = getenv("DISPLAY");
        if (!disp_env || disp_env[0] == '\0') {
            return VF_OK;
        }
        dpy = XOpenDisplay(disp_env);
        if (!dpy) {
            return VF_OK;
        }
        close_after = true;
    }

    g_x11_scoped_err = 0;
    XErrorHandler prev = XSetErrorHandler(on_scoped_x11_error);

    Window root = DefaultRootWindow(dpy);
    Window active_win = None;
    Atom net_active = XInternAtom(dpy, "_NET_ACTIVE_WINDOW", False);
    Atom actual_type = None;
    int actual_format = 0;
    unsigned long nitems = 0;
    unsigned long bytes_after = 0;
    unsigned char *prop_data = NULL;

    if (XGetWindowProperty(
            dpy,
            root,
            net_active,
            0,
            1,
            False,
            XA_WINDOW,
            &actual_type,
            &actual_format,
            &nitems,
            &bytes_after,
            &prop_data) == Success && prop_data) {
        if (actual_type == XA_WINDOW && actual_format == 32 && nitems >= 1) {
            active_win = *(const Window *)prop_data;
        }
        XFree(prop_data);
    }

    if (active_win == None || active_win == PointerRoot) {
        int revert_to = 0;
        XGetInputFocus(dpy, &active_win, &revert_to);
    }

    if (active_win != None && active_win != PointerRoot && active_win != root) {
        Atom net_wm_name = XInternAtom(dpy, "_NET_WM_NAME", False);
        Atom utf8_string = XInternAtom(dpy, "UTF8_STRING", False);
        Window cur = active_win;
        Window chosen_xid = active_win;

        for (int depth = 0; depth < 8 && cur != None && cur != root; ++depth) {
            if (out_ctx->window_title[0] == '\0') {
                read_x11_utf8_or_string_prop(
                    dpy,
                    cur,
                    net_wm_name,
                    utf8_string,
                    out_ctx->window_title,
                    sizeof(out_ctx->window_title)
                );
                if (out_ctx->window_title[0] == '\0') {
                    read_x11_utf8_or_string_prop(
                        dpy,
                        cur,
                        XA_WM_NAME,
                        utf8_string,
                        out_ctx->window_title,
                        sizeof(out_ctx->window_title)
                    );
                }
            }

            if (out_ctx->wm_class[0] == '\0') {
                Atom cls_type = None;
                int cls_fmt = 0;
                unsigned long cls_nitems = 0;
                unsigned long cls_after = 0;
                unsigned char *cls_data = NULL;
                if (XGetWindowProperty(
                        dpy,
                        cur,
                        XA_WM_CLASS,
                        0,
                        128,
                        False,
                        XA_STRING,
                        &cls_type,
                        &cls_fmt,
                        &cls_nitems,
                        &cls_after,
                        &cls_data) == Success && cls_data) {
                    if (cls_fmt == 8 && cls_nitems > 0) {
                        const char *raw = (const char *)cls_data;
                        size_t inst_len = strnlen(raw, (size_t)cls_nitems);
                        size_t copy_inst = inst_len < (sizeof(out_ctx->wm_instance) - 1)
                            ? inst_len
                            : (sizeof(out_ctx->wm_instance) - 1);
                        memcpy(out_ctx->wm_instance, raw, copy_inst);
                        out_ctx->wm_instance[copy_inst] = '\0';

                        if (inst_len + 1 < (size_t)cls_nitems) {
                            const char *cls_ptr = raw + inst_len + 1;
                            size_t rem = (size_t)cls_nitems - (inst_len + 1);
                            size_t cls_len = strnlen(cls_ptr, rem);
                            size_t copy_cls = cls_len < (sizeof(out_ctx->wm_class) - 1)
                                ? cls_len
                                : (sizeof(out_ctx->wm_class) - 1);
                            memcpy(out_ctx->wm_class, cls_ptr, copy_cls);
                            out_ctx->wm_class[copy_cls] = '\0';
                        } else {
                            snprintf(
                                out_ctx->wm_class,
                                sizeof(out_ctx->wm_class),
                                "%s",
                                out_ctx->wm_instance
                            );
                        }
                        chosen_xid = cur;
                    }
                    XFree(cls_data);
                }
            }

            if (out_ctx->wm_class[0] != '\0' && out_ctx->window_title[0] != '\0') {
                break;
            }

            Window root_ret = None;
            Window parent_ret = None;
            Window *children = NULL;
            unsigned int nchildren = 0;
            if (!XQueryTree(dpy, cur, &root_ret, &parent_ret, &children, &nchildren)) {
                break;
            }
            if (children) {
                XFree(children);
            }
            cur = parent_ret;
        }

        out_ctx->found = true;
        out_ctx->window_xid = (uint64_t)chosen_xid;
    }

    XSync(dpy, False);
    XSetErrorHandler(prev);
    if (close_after) {
        XCloseDisplay(dpy);
    }
    return VF_OK;
}

bool vf_linux_x11_has_xtest(void) {
    const char *disp_name = getenv("DISPLAY");
    if (!disp_name || disp_name[0] == '\0') {
        return false;
    }
    Display *dpy = XOpenDisplay(disp_name);
    if (!dpy) {
        return false;
    }
    int ev_base = 0;
    int err_base = 0;
    int maj = 0;
    int min = 0;
    bool ok = XTestQueryExtension(dpy, &ev_base, &err_base, &maj, &min) != False;
    XCloseDisplay(dpy);
    return ok;
}

static GdkDisplay *ensure_gtk_display_for_clipboard(void) {
    if (!g_desktop.initialized) {
        const char *wl_env = getenv("WAYLAND_DISPLAY");
        const char *x11_env = getenv("DISPLAY");
        if ((!wl_env || wl_env[0] == '\0') && (!x11_env || x11_env[0] == '\0')) {
            return NULL;
        }
        int argc = 0;
        char **argv = NULL;
        if (!gtk_init_check(&argc, &argv)) {
            return NULL;
        }
    }
    return gdk_display_get_default();
}

int32_t vf_linux_clipboard_get_utf8(char **out_utf8, size_t *out_len, bool *out_has_text) {
    if (!out_utf8 || !out_len || !out_has_text) {
        return VF_ERR_INVALID_VALUE;
    }
    *out_utf8 = NULL;
    *out_len = 0;
    *out_has_text = false;

    GdkDisplay *dpy = ensure_gtk_display_for_clipboard();
    if (!dpy) {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    vf_linux_desktop_pump_events();
    GtkClipboard *cb = gtk_clipboard_get_for_display(dpy, GDK_SELECTION_CLIPBOARD);
    if (!cb) {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    gchar *text = gtk_clipboard_wait_for_text(cb);
    if (text) {
        *out_utf8 = text;
        *out_len = strlen(text);
        *out_has_text = true;
    }
    vf_linux_desktop_pump_events();
    return VF_OK;
}

void vf_linux_clipboard_free_utf8(char *utf8_ptr) {
    if (utf8_ptr) {
        g_free(utf8_ptr);
    }
}

int32_t vf_linux_clipboard_set_utf8(const char *utf8_ptr, size_t utf8_len) {
    GdkDisplay *dpy = ensure_gtk_display_for_clipboard();
    if (!dpy) {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    GtkClipboard *cb = gtk_clipboard_get_for_display(dpy, GDK_SELECTION_CLIPBOARD);
    if (!cb) {
        return VF_ERR_CONTEXT_UNAVAILABLE;
    }
    if (!utf8_ptr) {
        gtk_clipboard_clear(cb);
    } else {
        gtk_clipboard_set_text(cb, utf8_ptr, (gint)utf8_len);
    }
    /* Flush XSetSelectionOwner to the X server before XTestFakeKeyEvent synthesizes Ctrl+V on another connection. */
    gdk_display_flush(dpy);
    if (GDK_IS_X11_DISPLAY(dpy)) {
        XSync(GDK_DISPLAY_XDISPLAY(dpy), False);
    }
    vf_linux_desktop_pump_events();
    return VF_OK;
}

static void release_if_keycode_held(Display *dpy, const char keymap[32], KeySym sym) {
    KeyCode kc = XKeysymToKeycode(dpy, sym);
    if (kc == 0) {
        return;
    }
    unsigned int byte_idx = ((unsigned int)kc) >> 3;
    unsigned int bit_mask = 1u << (((unsigned int)kc) & 7u);
    if (byte_idx < 32 && (((unsigned char)keymap[byte_idx]) & bit_mask) != 0) {
        XTestFakeKeyEvent(dpy, kc, False, CurrentTime);
    }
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

    char keymap[32] = {0};
    XQueryKeymap(dpy, keymap);
    const KeySym non_ctrl_mods[] = {
        XK_Alt_L,
        XK_Alt_R,
        XK_ISO_Level3_Shift,
        XK_Meta_L,
        XK_Meta_R,
        XK_Super_L,
        XK_Super_R,
        XK_Hyper_L,
        XK_Hyper_R,
        XK_Control_R
    };
    for (size_t i = 0; i < sizeof(non_ctrl_mods) / sizeof(non_ctrl_mods[0]); ++i) {
        release_if_keycode_held(dpy, keymap, non_ctrl_mods[i]);
    }
    if (!terminal_shift) {
        release_if_keycode_held(dpy, keymap, XK_Shift_L);
        release_if_keycode_held(dpy, keymap, XK_Shift_R);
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
    XSync(dpy, False);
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
        (vf_linux_classify_hud_backend("wayland-0", ":0", "ubuntu:GNOME", false) ==
         VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND);
    out_report->wayland_layer_shell_guard_verified =
        (vf_linux_classify_hud_backend("wayland-1", NULL, "Hyprland", true) ==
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
    out_report->focus_preserved_across_all_states = focus_ok;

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
                      out_report->wayland_layer_shell_guard_verified;

    return all_passed ? VF_OK : VF_ERR_INVALID_VALUE;
}
