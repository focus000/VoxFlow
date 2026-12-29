/*
 * wlr-layer-shell-unstable-v1 Wayland client protocol definitions.
 * Copyright © 2017 Drew DeVault (MIT License, wlr-protocols).
 */

#ifndef VF_WLR_LAYER_SHELL_PROTOCOL_H
#define VF_WLR_LAYER_SHELL_PROTOCOL_H

#include <stdint.h>
#include <wayland-client.h>

struct zwlr_layer_shell_v1;
struct zwlr_layer_surface_v1;

enum zwlr_layer_shell_v1_layer {
    ZWLR_LAYER_SHELL_V1_LAYER_BACKGROUND = 0,
    ZWLR_LAYER_SHELL_V1_LAYER_BOTTOM = 1,
    ZWLR_LAYER_SHELL_V1_LAYER_TOP = 2,
    ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY = 3,
};

enum zwlr_layer_surface_v1_keyboard_interactivity {
    ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE = 0,
    ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_EXCLUSIVE = 1,
    ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_ON_DEMAND = 2,
};

enum zwlr_layer_surface_v1_anchor {
    ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP = 1,
    ZWLR_LAYER_SURFACE_V1_ANCHOR_BOTTOM = 2,
    ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT = 4,
    ZWLR_LAYER_SURFACE_V1_ANCHOR_RIGHT = 8,
};

struct zwlr_layer_surface_v1_listener {
    void (*configure)(
        void *data,
        struct zwlr_layer_surface_v1 *surface,
        uint32_t serial,
        uint32_t width,
        uint32_t height
    );
    void (*closed)(void *data, struct zwlr_layer_surface_v1 *surface);
};

static const struct wl_interface vf_stub_xdg_popup_interface = {
    "xdg_popup", 1, 0, NULL, 0, NULL
};

static const struct wl_interface zwlr_layer_surface_v1_interface;

static const struct wl_interface *vf_layer_shell_types[] = {
    NULL,
    NULL,
    NULL,
    NULL,
    &zwlr_layer_surface_v1_interface,
    &wl_surface_interface,
    &wl_output_interface,
    NULL,
    NULL,
    &vf_stub_xdg_popup_interface,
};

static const struct wl_message zwlr_layer_shell_v1_requests[] = {
    { "get_layer_surface", "no?ous", vf_layer_shell_types + 4 },
    { "destroy", "3", vf_layer_shell_types + 0 },
};

static const struct wl_interface zwlr_layer_shell_v1_interface = {
    "zwlr_layer_shell_v1", 4,
    2, zwlr_layer_shell_v1_requests,
    0, NULL,
};

static const struct wl_message zwlr_layer_surface_v1_requests[] = {
    { "set_size", "uu", vf_layer_shell_types + 0 },
    { "set_anchor", "u", vf_layer_shell_types + 0 },
    { "set_exclusive_zone", "i", vf_layer_shell_types + 0 },
    { "set_margin", "iiii", vf_layer_shell_types + 0 },
    { "set_keyboard_interactivity", "u", vf_layer_shell_types + 0 },
    { "get_popup", "o", vf_layer_shell_types + 9 },
    { "ack_configure", "u", vf_layer_shell_types + 0 },
    { "destroy", "", vf_layer_shell_types + 0 },
    { "set_layer", "2u", vf_layer_shell_types + 0 },
};

static const struct wl_message zwlr_layer_surface_v1_events[] = {
    { "configure", "uuu", vf_layer_shell_types + 0 },
    { "closed", "", vf_layer_shell_types + 0 },
};

static const struct wl_interface zwlr_layer_surface_v1_interface = {
    "zwlr_layer_surface_v1", 4,
    9, zwlr_layer_surface_v1_requests,
    2, zwlr_layer_surface_v1_events,
};

static inline struct zwlr_layer_surface_v1 *
zwlr_layer_shell_v1_get_layer_surface(
    struct zwlr_layer_shell_v1 *shell,
    struct wl_surface *surface,
    struct wl_output *output,
    uint32_t layer,
    const char *ns
) {
    struct wl_proxy *id = wl_proxy_marshal_flags(
        (struct wl_proxy *)shell,
        0,
        &zwlr_layer_surface_v1_interface,
        wl_proxy_get_version((struct wl_proxy *)shell),
        0,
        NULL,
        surface,
        output,
        layer,
        ns
    );
    return (struct zwlr_layer_surface_v1 *)id;
}

static inline void
zwlr_layer_shell_v1_destroy_safe(struct zwlr_layer_shell_v1 *shell) {
    if (!shell) {
        return;
    }
    if (wl_proxy_get_version((struct wl_proxy *)shell) >= 3) {
        wl_proxy_marshal_flags(
            (struct wl_proxy *)shell,
            1,
            NULL,
            wl_proxy_get_version((struct wl_proxy *)shell),
            WL_MARSHAL_FLAG_DESTROY
        );
    } else {
        wl_proxy_destroy((struct wl_proxy *)shell);
    }
}

static inline int
zwlr_layer_surface_v1_add_listener(
    struct zwlr_layer_surface_v1 *surface,
    const struct zwlr_layer_surface_v1_listener *listener,
    void *data
) {
    return wl_proxy_add_listener((struct wl_proxy *)surface, (void (**)(void))listener, data);
}

static inline void
zwlr_layer_surface_v1_set_size(struct zwlr_layer_surface_v1 *surface, uint32_t width, uint32_t height) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        0,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        0,
        width,
        height
    );
}

static inline void
zwlr_layer_surface_v1_set_anchor(struct zwlr_layer_surface_v1 *surface, uint32_t anchor) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        1,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        0,
        anchor
    );
}

static inline void
zwlr_layer_surface_v1_set_exclusive_zone(struct zwlr_layer_surface_v1 *surface, int32_t zone) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        2,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        0,
        zone
    );
}

static inline void
zwlr_layer_surface_v1_set_margin(
    struct zwlr_layer_surface_v1 *surface,
    int32_t top,
    int32_t right,
    int32_t bottom,
    int32_t left
) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        3,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        0,
        top,
        right,
        bottom,
        left
    );
}

static inline void
zwlr_layer_surface_v1_set_keyboard_interactivity(
    struct zwlr_layer_surface_v1 *surface,
    uint32_t interactivity
) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        4,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        0,
        interactivity
    );
}

static inline void
zwlr_layer_surface_v1_ack_configure(struct zwlr_layer_surface_v1 *surface, uint32_t serial) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        6,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        0,
        serial
    );
}

static inline void
zwlr_layer_surface_v1_destroy(struct zwlr_layer_surface_v1 *surface) {
    wl_proxy_marshal_flags(
        (struct wl_proxy *)surface,
        7,
        NULL,
        wl_proxy_get_version((struct wl_proxy *)surface),
        WL_MARSHAL_FLAG_DESTROY
    );
}

#endif
