#ifndef VOXFLOW_LINUX_DESKTOP_BRIDGE_H
#define VOXFLOW_LINUX_DESKTOP_BRIDGE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "voxflow.h"

#ifdef __cplusplus
extern "C" {
#endif

enum VfLinuxHudBackendTag {
    VF_LINUX_HUD_NONE = 0,
    VF_LINUX_HUD_WAYLAND_LAYER_SHELL = 1,
    VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND = 2,
    VF_LINUX_HUD_X11_OVERRIDE_REDIRECT = 3
};

enum VfLinuxTrayActionTag {
    VF_LINUX_TRAY_ACTION_NONE = 0,
    VF_LINUX_TRAY_ACTION_PAIR_BEAN = 1,
    VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC = 2,
    VF_LINUX_TRAY_ACTION_UNPAIR_BEAN = 3,
    VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION = 4
};

typedef struct VfLinuxHudSelfTestReport {
    uint32_t backend_tag;
    bool override_redirect;
    bool has_rgba_32bit_visual;
    bool has_notification_type_atom;
    bool has_above_state_atom;
    bool input_shape_is_empty;
    bool focus_preserved_across_all_states;
    bool saw_176x40;
    bool saw_212x40;
    bool saw_380x88;
    bool unmapped_on_idle;
    bool mutter_guard_verified;
    bool wayland_layer_shell_guard_verified;
} VfLinuxHudSelfTestReport;

/** Pure classifier testing Wayland layer-shell, GNOME Mutter focus-steal suppression, and X11 selection. */
uint32_t vf_linux_classify_hud_backend(
    const char *wayland_display,
    const char *x11_display,
    const char *xdg_current_desktop,
    bool layer_shell_supported
);

/** Initializes the GTK floating capsule HUD and optional StatusNotifierItem tray without stealing focus. */
int32_t vf_linux_desktop_init(uint32_t *out_backend_tag);

/** Applies an immutable HUD snapshot (`176x40`, `212x40`, `380x88`) and updates StatusNotifierItem tray state. */
int32_t vf_linux_desktop_apply_hud(const VfHudSnapshot *snapshot);

/** Pumps pending non-blocking GLib/GTK/D-Bus main-context events. */
void vf_linux_desktop_pump_events(void);

/** Updates cached Anker Recording Bean status reflected in the StatusNotifierItem tray menu. */
void vf_linux_desktop_set_bean_tray_state(
    uint32_t bean_phase_tag,
    bool hot_mic_standby,
    int32_t bean_battery_pct,
    const char *bean_status_utf8
);

/** Pops the next queued `VfLinuxTrayActionTag` (`VF_LINUX_TRAY_ACTION_NONE` when empty). */
uint32_t vf_linux_desktop_poll_tray_action(void);

/** Releases GTK HUD window, X11 handles, and StatusNotifierItem D-Bus registration. */
void vf_linux_desktop_shutdown(void);

/** Synthesizes `Ctrl+V` or `Ctrl+Shift+V` over X11 `XTestFakeKeyEvent` when no IME context is active. */
int32_t vf_linux_x11_send_paste_shortcut(bool terminal_shift);

/** Executes the headless X11/Xvfb HUD verification suite across all state transitions. */
int32_t vf_linux_hud_self_test(VfLinuxHudSelfTestReport *out_report);

#ifdef __cplusplus
}
#endif

#endif
