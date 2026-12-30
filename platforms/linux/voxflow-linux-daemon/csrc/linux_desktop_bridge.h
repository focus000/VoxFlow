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

#define VF_LINUX_DEBUG_VERSION_CAP 32u
#define VF_LINUX_DEBUG_HARDWARE_CAP 160u
#define VF_LINUX_DEBUG_SESSION_CAP 64u
#define VF_LINUX_DEBUG_AUDIO_CAP 96u
#define VF_LINUX_DEBUG_APP_CAP 96u
#define VF_LINUX_DEBUG_TEXT_CAP 512u
#define VF_LINUX_DEBUG_PATH_CAP 512u
#define VF_LINUX_DEBUG_MAX_ROWS 20u

enum VfLinuxTrayActionTag {
    VF_LINUX_TRAY_ACTION_NONE = 0,
    VF_LINUX_TRAY_ACTION_PAIR_BEAN = 1,
    VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC = 2,
    VF_LINUX_TRAY_ACTION_UNPAIR_BEAN = 3,
    VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION = 4,
    VF_LINUX_TRAY_ACTION_OPEN_DEBUG = 5,
    VF_LINUX_TRAY_ACTION_CYCLE_QWEN = 6,
    VF_LINUX_TRAY_ACTION_SET_ASR_AUTO = 7,
    VF_LINUX_TRAY_ACTION_SET_ASR_SENSE_VOICE = 8,
    VF_LINUX_TRAY_ACTION_SET_ASR_ZIPFORMER = 9,
    VF_LINUX_TRAY_ACTION_SET_QWEN_AUTO = 10,
    VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON = 11,
    VF_LINUX_TRAY_ACTION_SET_QWEN_OFF = 12,
    VF_LINUX_TRAY_ACTION_SET_QWEN_BYPASS = 13,
    VF_LINUX_TRAY_ACTION_CLEAR_DEBUG_HISTORY = 14,
    VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_0_6B = 15,
    VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_1_7B = 16,
    VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_AUTO = 17,
    VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_0_6B = 18,
    VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_2B = 19,
    VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_4B = 20
};

typedef struct VfLinuxDebugInspectorState {
    uint32_t asr_model_tag;
    uint32_t qwen_mode_tag;
    uint32_t qwen_backend_tag;
    uint32_t installed_asr_mask;
    uint32_t installed_qwen_mask;
    uint32_t bean_phase_tag;
    int32_t bean_battery_pct;
    int32_t case_battery_pct;
    float rms_dbfs;
    bool qwen_available;
    bool secure_field_active;
    bool bean_hot_mic_standby;
    char version_utf8[VF_LINUX_DEBUG_VERSION_CAP];
    char hardware_utf8[VF_LINUX_DEBUG_HARDWARE_CAP];
    char session_state_utf8[VF_LINUX_DEBUG_SESSION_CAP];
    char audio_backend_utf8[VF_LINUX_DEBUG_AUDIO_CAP];
    char bean_mac_utf8[VF_BEAN_MAC_UTF8_CAP];
    char bean_firmware_utf8[VF_BEAN_FIRMWARE_UTF8_CAP];
    char bean_status_utf8[VF_BEAN_STATUS_UTF8_CAP];
} VfLinuxDebugInspectorState;

typedef struct VfLinuxDebugUtteranceRow {
    uint64_t utterance_id;
    uint64_t duration_ms;
    uint64_t latency_ms;
    uint32_t source_tag;
    uint32_t asr_model_tag;
    uint32_t qwen_mode_tag;
    uint32_t qwen_backend_tag;
    uint32_t polish_tier_tag;
    float rms_dbfs;
    char app_profile_utf8[VF_LINUX_DEBUG_APP_CAP];
    char raw_utf8[VF_LINUX_DEBUG_TEXT_CAP];
    char polished_utf8[VF_LINUX_DEBUG_TEXT_CAP];
    char wav_path_utf8[VF_LINUX_DEBUG_PATH_CAP];
} VfLinuxDebugUtteranceRow;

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

/** Pure display-backend classifier selecting Wayland `zwlr_layer_shell_v1`, suppressing non-layer-shell Wayland compositors, or selecting X11. */
uint32_t vf_linux_classify_hud_backend(
    const char *wayland_display,
    const char *x11_display,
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

/** Synchronizes live pipeline overrides, Anker Bean telemetry, RMS meter, and recent utterances into the GTK3 Debug Inspector. */
void vf_linux_desktop_sync_debug_inspector(
    const VfLinuxDebugInspectorState *state,
    const VfLinuxDebugUtteranceRow *rows,
    size_t row_count,
    bool rows_changed
);

/** Opens and presents the native GTK3 Debug Inspector window without affecting floating HUD focus-steal invariants. */
void vf_linux_desktop_open_debug_inspector(void);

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
