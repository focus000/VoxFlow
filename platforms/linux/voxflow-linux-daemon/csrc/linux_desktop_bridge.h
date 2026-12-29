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

enum VfLinuxHotkeyEventKind {
    VF_LINUX_HOTKEY_EVENT_NONE = 0,
    VF_LINUX_HOTKEY_EVENT_TRIGGER_DOWN = 1,
    VF_LINUX_HOTKEY_EVENT_TRIGGER_UP = 2,
    VF_LINUX_HOTKEY_EVENT_ESCAPE = 3
};

typedef struct VfLinuxHotkeyStatus {
    bool display_connected;
    bool grab_succeeded;
    bool used_fallback;
    bool escape_grabbed;
    char requested_shortcut[32];
    char active_shortcut[32];
    char error_detail[128];
} VfLinuxHotkeyStatus;

typedef struct VfLinuxHotkeyEvent {
    uint32_t kind;
    uint64_t x11_time_ms;
} VfLinuxHotkeyEvent;

typedef struct VfLinuxX11WindowContext {
    bool found;
    uint64_t window_xid;
    char wm_instance[128];
    char wm_class[128];
    char window_title[256];
} VfLinuxX11WindowContext;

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

/** Atomically drains queued StatusNotifierItem primary `Activate` click count. */
uint32_t vf_linux_desktop_take_tray_toggle_requests(void);

/** Atomically drains queued StatusNotifierItem `SecondaryActivate` click count. */
uint32_t vf_linux_desktop_take_tray_cancel_requests(void);

/** Releases GTK HUD window, X11 handles, and StatusNotifierItem D-Bus registration. */
void vf_linux_desktop_shutdown(void);

/** Initializes X11 root-window global hotkey grab across Lock/NumLock masks with non-fatal BadAccess fallback. */
int32_t vf_linux_x11_hotkey_init(
    const char *preferred_shortcut,
    bool allow_fallback,
    VfLinuxHotkeyStatus *out_status
);

/** Copies current X11 global hotkey and dynamic Escape grab status. */
void vf_linux_x11_hotkey_get_status(VfLinuxHotkeyStatus *out_status);

/** Dynamically grabs or ungrabs `XK_Escape` on X11 root window only while a dictation session is active. */
int32_t vf_linux_x11_set_escape_grab(bool active);

/** Polls next physical X11 hotkey event while filtering synthetic auto-repeat KeyRelease/KeyPress pairs. */
bool vf_linux_x11_poll_hotkey_event(VfLinuxHotkeyEvent *out_event);

/** Ungrabs X11 global trigger and Escape keys and closes the dedicated hotkey X11 connection. */
void vf_linux_x11_hotkey_shutdown(void);

/** Reads `_NET_ACTIVE_WINDOW` (`WM_CLASS` and `_NET_WM_NAME`) on X11 with non-fatal BadWindow protection. */
int32_t vf_linux_x11_query_active_window(VfLinuxX11WindowContext *out_ctx);

/** Returns true when an X11 display is reachable and supports the `XTest` key-synthesis extension. */
bool vf_linux_x11_has_xtest(void);

/** Reads UTF-8 text from the native GTK3 `GDK_SELECTION_CLIPBOARD` selection without external CLI tools. */
int32_t vf_linux_clipboard_get_utf8(char **out_utf8, size_t *out_len, bool *out_has_text);

/** Frees a UTF-8 buffer returned by `vf_linux_clipboard_get_utf8`. */
void vf_linux_clipboard_free_utf8(char *utf8_ptr);

/** Writes UTF-8 text (or clears when `utf8_ptr == NULL`) on GTK3 `GDK_SELECTION_CLIPBOARD` and syncs X11 selection owner. */
int32_t vf_linux_clipboard_set_utf8(const char *utf8_ptr, size_t utf8_len);

/** Synthesizes `Ctrl+V` or `Ctrl+Shift+V` over X11 `XTestFakeKeyEvent` after releasing held non-Ctrl modifiers. */
int32_t vf_linux_x11_send_paste_shortcut(bool terminal_shift);

/** Executes the headless X11/Xvfb HUD verification suite across all state transitions. */
int32_t vf_linux_hud_self_test(VfLinuxHudSelfTestReport *out_report);

#ifdef __cplusplus
}
#endif

#endif
