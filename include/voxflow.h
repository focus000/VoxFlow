#ifndef VOXFLOW_H
#define VOXFLOW_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Major C99 ABI version exported by `libvoxflow_ffi`. */
#define VF_ABI_VERSION 1u

/** Fixed UTF-8 byte capacity of `VfHudSnapshot.ghost_utf8` (always NUL-terminated). */
#define VF_HUD_GHOST_BUF_CAP 512u

/** Fixed UTF-8 byte capacity of `VfHudSnapshot` timer and badge labels (always NUL-terminated). */
#define VF_HUD_LABEL_BUF_CAP 16u

/** Fixed UTF-8 byte capacity of `VfBeanTransportCmd.peripheral_hint` (always NUL-terminated). */
#define VF_BEAN_PERIPHERAL_HINT_CAP 64u

/** Fixed UTF-8 byte capacity of `VfBeanDriveOutcome.paired_mac_utf8` (always NUL-terminated). */
#define VF_BEAN_MAC_UTF8_CAP 24u

/** Fixed UTF-8 byte capacity of `VfBeanDriveOutcome.firmware_utf8` (always NUL-terminated). */
#define VF_BEAN_FIRMWARE_UTF8_CAP 16u

/** Fixed UTF-8 byte capacity of `VfBeanDriveOutcome.status_utf8` (always NUL-terminated). */
#define VF_BEAN_STATUS_UTF8_CAP 128u

/** Anker Soundcore Work (`D3200`) primary BLE GATT service UUID. */
#define VF_BEAN_SERVICE_UUID "020cf5da-0000-1000-8000-00805f9b34fb"

/** Anker Soundcore Work (`D3200`) BLE GATT write characteristic UUID (`08 EE` TX). */
#define VF_BEAN_WRITE_CHAR_UUID "00007777-0000-1000-8000-00805f9b34fb"

/** Anker Soundcore Work (`D3200`) BLE GATT notify characteristic UUID (`09 FF` RX). */
#define VF_BEAN_NOTIFY_CHAR_UUID "00008888-0000-1000-8000-00805f9b34fb"

/** Negative FFI status codes (`0` = success). */
enum VfStatusCode {
    VF_OK = 0,
    VF_ERR_INVALID_VALUE = -1,
    VF_ERR_HARDWARE_PROBE = -2,
    VF_ERR_MODEL_LOAD = -3,
    VF_ERR_INFERENCE = -4,
    VF_ERR_AUDIO_STREAM = -5,
    VF_ERR_CONTEXT_UNAVAILABLE = -6,
    VF_ERR_INJECTION_REJECTED = -7,
    VF_ERR_LEXICON_STORE = -8,
    VF_ERR_CANCELLED = -9,
    VF_ERR_BUFFER_TOO_SMALL = -10,
    VF_ERR_PANIC = -99
};

/** Exhaustive `VoxSessionState` discriminant tags. */
enum VfSessionStateTag {
    VF_STATE_IDLE = 0,
    VF_STATE_CAPTURING = 1,
    VF_STATE_POLISHING = 2,
    VF_STATE_INJECTING = 3,
    VF_STATE_COMMITTED_WATCH = 4,
    VF_STATE_NOTICE = 5
};

/** Single-hotkey activation mode discriminant tags (`220ms` hysteresis + `300ms` double-tap). */
enum VfTriggerModeTag {
    VF_TRIGGER_PUSH_TO_TALK = 0,
    VF_TRIGGER_TOGGLE_TO_TALK = 1,
    VF_TRIGGER_HANDS_FREE_LOCKED = 2
};

/** Active target application context classification tags. */
enum VfContextProfileTag {
    VF_CONTEXT_PROSE_DOCUMENT = 0,
    VF_CONTEXT_CODE_IDE = 1,
    VF_CONTEXT_TERMINAL_CLI = 2,
    VF_CONTEXT_CHAT_MESSAGING = 3,
    VF_CONTEXT_EMAIL = 4,
    VF_CONTEXT_SELECTED_TEXT_COMMAND = 5
};

/** Optional Chinese script variant lock tags. */
enum VfChineseScriptTag {
    VF_CHINESE_SCRIPT_AUTO = 0,
    VF_CHINESE_SCRIPT_SIMPLIFIED = 1,
    VF_CHINESE_SCRIPT_TRADITIONAL_TW = 2,
    VF_CHINESE_SCRIPT_TRADITIONAL_HK = 3
};

/** Canonical floating HUD capsule geometry variants (`176x40`, `212x40`, `380x88`). */
enum VfHudGeometryTag {
    VF_HUD_COMPACT_176X40 = 0,
    VF_HUD_LATCHED_212X40 = 1,
    VF_HUD_GHOST_380X88 = 2
};

/** Semantic HUD signal indicator variants. */
enum VfHudSignalTag {
    VF_SIGNAL_HIDDEN = 0,
    VF_SIGNAL_REC_VERMILION = 1,
    VF_SIGNAL_LATCHED_AMBER = 2,
    VF_SIGNAL_POLISH_CERULEAN = 3,
    VF_SIGNAL_READY_JADE = 4,
    VF_SIGNAL_ALERT_AMBER = 5
};

/** Opaque handle owning a `VoxOrchestrator` and its registered callbacks. */
typedef struct VfSessionHandle VfSessionHandle;

/** Focused editor and surrounding caret snapshot supplied at `vf_session_trigger_down`. */
typedef struct VfContextSnapshot {
    uint32_t profile_tag;
    uint32_t chinese_script_tag;
    const char *app_name;
    const char *app_id;
    const char *window_title;
    const char *locale;
    const char *language_hint;
    const char *cursor_before;
    const char *cursor_after;
    const char *selected_text;
    const char *screen_context;
    bool is_secure_field;
    bool supports_inline_preedit;
} VfContextSnapshot;

/** Render-ready, pointer-free HUD capsule projection emitted via `VfClientCallbacks.on_hud_update`. */
typedef struct VfHudSnapshot {
    bool visible;
    bool can_take_focus;
    bool secure_lock;
    bool ghost_has_top_fade;
    uint32_t state_tag;
    uint32_t trigger_mode;
    uint32_t geometry_tag;
    uint32_t signal_tag;
    uint32_t context_badge_tag;
    uint16_t width_pt;
    uint16_t height_pt;
    uint16_t corner_radius_pt;
    uint16_t ghost_visual_lines;
    uint64_t session_id;
    uint64_t elapsed_ms;
    float rms_dbfs;
    float bars[9];
    size_t ghost_utf8_len;
    char elapsed_label[VF_HUD_LABEL_BUF_CAP];
    char badge_label[VF_HUD_LABEL_BUF_CAP];
    char ghost_utf8[VF_HUD_GHOST_BUF_CAP];
} VfHudSnapshot;

/** Per-frame neural VAD callback returning speech probability in `[0.0, 1.0]`. */
typedef int32_t (*VfVadProbFn)(
    void *user_data,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    float *out_speech_prob
);

/** Streaming ASR callback pushing PCM samples and writing optional partial UTF-8 text. */
typedef int32_t (*VfStreamPushPcmFn)(
    void *user_data,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    char *out_partial_utf8,
    size_t out_cap,
    size_t *out_written
);

/** Resets VAD and streaming ASR encoder state for a new utterance segment. */
typedef int32_t (*VfStreamResetFn)(void *user_data);

/** Final utterance ASR callback writing UTF-8 transcript bytes for the sealed segment. */
typedef int32_t (*VfFinalTranscribeFn)(
    void *user_data,
    char *out_final_utf8,
    size_t out_cap,
    size_t *out_written
);

/** Post-ASR `< 80 ms` neural polish callback writing refined UTF-8 bytes. */
typedef int32_t (*VfNeuralPolishFn)(
    void *user_data,
    const char *raw_utf8,
    size_t raw_len,
    uint32_t profile_tag,
    const char *selected_utf8,
    size_t selected_len,
    bool is_secure_field,
    char *out_polished_utf8,
    size_t out_cap,
    size_t *out_written
);

/** Optional release hook invoked when `VfSessionHandle` is destroyed. */
typedef void (*VfDestroyUserDataFn)(void *user_data);

/** Downward neural inference callback table (e.g., macOS/iOS Swift `CoreMLANEBridge`). */
typedef struct VfNeuralBackendVTable {
    void *user_data;
    uint32_t vad_frame_samples;
    uint32_t vad_sample_rate_hz;
    VfVadProbFn vad_prob;
    VfStreamPushPcmFn stream_push_pcm;
    VfStreamResetFn stream_reset;
    VfFinalTranscribeFn final_transcribe;
    VfNeuralPolishFn neural_polish;
    VfDestroyUserDataFn destroy;
} VfNeuralBackendVTable;

/** Updates inline IME preedit (`MarkedText` / `ITfComposition` / Fcitx5 / IBus). */
typedef int32_t (*VfOnSetPreeditFn)(
    void *user_data,
    const char *utf8_ptr,
    size_t utf8_len
);

/** Clears active inline IME preedit composition (`ZeroOrphanPreedit`). */
typedef int32_t (*VfOnClearPreeditFn)(void *user_data);

/** Atomically commits polished UTF-8 text into the target editor (`0` = committed, `< 0` = rejected). */
typedef int32_t (*VfOnCommitTextFn)(
    void *user_data,
    const char *utf8_ptr,
    size_t utf8_len,
    bool replace_selection
);

/** Replaces or deletes previously committed text during Two-Stage Undo (`<= 4s`). */
typedef int32_t (*VfOnReplaceLastCommitFn)(
    void *user_data,
    const char *old_utf8_ptr,
    size_t old_utf8_len,
    const char *new_utf8_ptr,
    size_t new_utf8_len
);

/** Delivers an immutable HUD snapshot to the non-activating floating capsule or Dynamic Island. */
typedef void (*VfOnHudUpdateFn)(
    void *user_data,
    const VfHudSnapshot *snapshot
);

/** Copies committed text to the system clipboard when a target field rejects direct IME injection. */
typedef int32_t (*VfOnClipboardFallbackFn)(
    void *user_data,
    const char *utf8_ptr,
    size_t utf8_len
);

/** Upward host IME, HUD, undo, and clipboard callbacks. */
typedef struct VfClientCallbacks {
    void *user_data;
    VfOnSetPreeditFn on_set_preedit;
    VfOnClearPreeditFn on_clear_preedit;
    VfOnCommitTextFn on_commit_text;
    VfOnReplaceLastCommitFn on_replace_last_commit;
    VfOnHudUpdateFn on_hud_update;
    VfOnClipboardFallbackFn on_clipboard_fallback;
    VfDestroyUserDataFn destroy;
} VfClientCallbacks;

/** Returns `VF_ABI_VERSION` (`1`). */
uint32_t vf_ffi_abi_version(void);

/** Returns a NUL-terminated UTF-8 description of the last error on the calling thread. */
const char *vf_last_error_ptr(void);

/** Copies the calling thread's last UTF-8 error message into `out_buf` and returns its byte length. */
size_t vf_last_error_copy(char *out_buf, size_t buf_cap);

/** Clears the calling thread's last recorded FFI error message. */
void vf_clear_last_error(void);

/** Returns `true` iff `raw_utf8` and `profile_tag` require Tier-3 neural SLM polish rather than `< 0.05ms` deterministic Tier-1/2 rules. */
bool vf_should_invoke_slm_polish(
    const char *raw_utf8,
    size_t raw_len,
    uint32_t profile_tag,
    bool is_secure_field
);

/** Creates a new `VfSessionHandle` wired to optional `VfNeuralBackendVTable` and `VfClientCallbacks`. */
int32_t vf_session_create(
    const VfNeuralBackendVTable *neural_vtable,
    const VfClientCallbacks *client_callbacks,
    VfSessionHandle **out_handle
);

/** Destroys `handle` and invokes any registered `destroy` callbacks (`NULL`-safe). */
void vf_session_destroy(VfSessionHandle *handle);

/** Loads a JSON array of `LexiconEntry` items into hotword biasing and `PolishRequest` context. */
int32_t vf_session_set_hotwords_json(
    VfSessionHandle *handle,
    const char *lexicon_json_utf8,
    size_t json_len
);

/** Handles hotkey/voice-pill press at `now_ms`, starting capture + `300ms` pre-roll at `0ms`. */
int32_t vf_session_trigger_down(
    VfSessionHandle *handle,
    uint64_t now_ms,
    const VfContextSnapshot *ctx
);

/** Handles hotkey/voice-pill release (`< 220ms` latches Toggle; `>= 220ms` PTT seals utterance). */
int32_t vf_session_trigger_up(VfSessionHandle *handle, uint64_t now_ms);

/** Enters `HandsFreeLocked` mode via double-tap. */
int32_t vf_session_double_tap(VfSessionHandle *handle, uint64_t now_ms);

/** Enters `HandsFreeLocked` mode via iOS Voice Bar swipe-up lock gesture. */
int32_t vf_session_swipe_up_lock(
    VfSessionHandle *handle,
    uint64_t now_ms,
    const VfContextSnapshot *ctx
);

/** Universal `< 1ms` `Esc` cancel from any state, clearing preedit, stopping mic, and bumping `SessionId`. */
int32_t vf_session_cancel(VfSessionHandle *handle, uint64_t now_ms);

/** Commits active `ToggleToTalk` or `HandsFreeLocked` speech on `Enter`. */
int32_t vf_session_enter_pressed(VfSessionHandle *handle, uint64_t now_ms);

/** Feeds standby PCM samples into the `300ms` pre-roll ring buffer while idle. */
int32_t vf_session_feed_preroll_pcm(
    VfSessionHandle *handle,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz
);

/** Streams live PCM audio samples (`16 kHz` nominal or resampled) into VAD, meter, and streaming ASR. */
int32_t vf_session_push_audio(
    VfSessionHandle *handle,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint64_t now_ms
);

/** Overrides the 9 HUD waveform meter bars (`[0.0, 1.0]`), or clears custom bars when `bars_9` is `NULL`. */
int32_t vf_session_set_custom_meter_bars(
    VfSessionHandle *handle,
    const float *bars_9
);

/** Executes Two-Stage Undo (`<= 4s`: Stage 1 reverts polished -> raw; Stage 2 deletes raw -> Idle). */
int32_t vf_session_undo(VfSessionHandle *handle, uint64_t now_ms);

/** Observes post-commit surrounding editor text within `15s` for implicit `UserLexicon` learning. */
int32_t vf_session_observe_surrounding_edit(
    VfSessionHandle *handle,
    uint64_t now_ms,
    const char *edited_utf8,
    size_t edited_len
);

/** Handles unexpected audio input disconnect (`break-ui` #12), rescuing and committing captured speech. */
int32_t vf_session_mic_disconnected(VfSessionHandle *handle, uint64_t now_ms);

/** Advances monotonic timer checks (`4s` notices, `15s` post-commit watch, HUD elapsed clock). */
int32_t vf_session_tick_timer(VfSessionHandle *handle, uint64_t now_ms);

/** Returns the current `VfSessionStateTag` (`VF_STATE_IDLE` if `handle` is `NULL`). */
uint32_t vf_session_state_tag(const VfSessionHandle *handle);

/** Returns the active `SessionId` (`0` when `Idle` or `Notice` or `handle == NULL`). */
uint64_t vf_session_current_id(const VfSessionHandle *handle);

/** Returns `true` iff active session audio capture is open (`false` whenever `Idle`). */
bool vf_session_is_mic_active(const VfSessionHandle *handle);

/** Projects the current HUD view-model at `now_ms` into `*out_snapshot`. */
int32_t vf_session_get_hud_snapshot(
    const VfSessionHandle *handle,
    uint64_t now_ms,
    VfHudSnapshot *out_snapshot
);

/** Returns the count of non-secure committed transcripts retained in the recent session history ring. */
size_t vf_session_history_count(const VfSessionHandle *handle);

/** Returns the count of queued `CommitObservation` records awaiting lexicon ingestion. */
size_t vf_session_observation_count(const VfSessionHandle *handle);

/** Pops the oldest `CommitObservation` serialized as UTF-8 JSON into `out_json_buf`. */
int32_t vf_session_pop_observation_json(
    VfSessionHandle *handle,
    char *out_json_buf,
    size_t buf_cap,
    size_t *out_written
);

/** Opaque handle owning a local multilingual `Silero VAD + SenseVoiceSmall-INT8 / Qwen3-ASR` engine. */
typedef struct VfMultilingualAsrHandle VfMultilingualAsrHandle;

/** Creates a zero-config multilingual ASR engine from `models_dir_utf8` (auto-discovers when `NULL` or empty). */
int32_t vf_multilingual_asr_create(
    const char *models_dir_utf8,
    VfMultilingualAsrHandle **out_handle
);

/** Destroys `handle` and releases loaded `ncnn` model weights (`NULL`-safe). */
void vf_multilingual_asr_destroy(VfMultilingualAsrHandle *handle);

/** Evaluates Stage-0 Silero VAD speech probability in `[0.0, 1.0]` for a mono PCM Float32 frame. */
int32_t vf_multilingual_asr_vad_prob(
    VfMultilingualAsrHandle *handle,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    float *out_speech_prob
);

/** Resets Silero VAD state, non-streaming VAD pause-piece buffers, and optional streaming Zipformer state. */
int32_t vf_multilingual_asr_reset(VfMultilingualAsrHandle *handle);

/** Pushes mono PCM Float32 audio into the active ASR engine (`""` partial for non-streaming recognizers; live partial only when optional `StreamingZipformer` is selected). */
int32_t vf_multilingual_asr_push_pcm(
    VfMultilingualAsrHandle *handle,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    char *out_partial_utf8,
    size_t out_cap,
    size_t *out_written
);

/** Finalizes the sealed utterance with SenseVoiceSmall (`VF_LANG_AUTO` `zh/en/ja/ko/yue`) and writes UTF-8 transcript bytes. */
int32_t vf_multilingual_asr_finalize(
    VfMultilingualAsrHandle *handle,
    char *out_final_utf8,
    size_t out_cap,
    size_t *out_written
);

/** Configures user lexicon hotwords (UTF-8 JSON array of `LexiconEntry`) on the streaming decoder. */
int32_t vf_multilingual_asr_set_hotwords_json(
    VfMultilingualAsrHandle *handle,
    const char *lexicon_json_utf8,
    size_t json_len
);

/** Opaque handle owning a pure-Rust Anker Soundcore Work (`D3200`) protocol, Opus/DSP, and pairing controller. */
typedef struct VfBeanHandle VfBeanHandle;

/** Exhaustive Anker Soundcore Work (`D3200`) lifecycle phase tags (`0..=9`). */
enum VfBeanPhaseTag {
    VF_BEAN_PHASE_UNPAIRED = 0,
    VF_BEAN_PHASE_SCANNING = 1,
    VF_BEAN_PHASE_CONNECTING = 2,
    VF_BEAN_PHASE_HANDSHAKING = 3,
    VF_BEAN_PHASE_AWAITING_CASE_BUTTON = 4,
    VF_BEAN_PHASE_AUTH_LOCKED = 5,
    VF_BEAN_PHASE_READY_IDLE = 6,
    VF_BEAN_PHASE_STARTING_STREAM = 7,
    VF_BEAN_PHASE_STREAMING_LIVE = 8,
    VF_BEAN_PHASE_DRAINING_TAIL = 9
};

/** Downward BLE GATT transport command tags emitted by `vf_bean_poll_transport_cmd`. */
enum VfBeanTransportCmdTag {
    VF_BEAN_CMD_NONE = 0,
    VF_BEAN_CMD_START_SCAN = 1,
    VF_BEAN_CMD_STOP_SCAN = 2,
    VF_BEAN_CMD_CONNECT = 3,
    VF_BEAN_CMD_DISCONNECT = 4,
    VF_BEAN_CMD_WRITE_GATT = 5
};

/** BLE GATT transport command polled by platform adapters (`CoreBluetooth`, `BlueZ`, `WinRT`). */
typedef struct VfBeanTransportCmd {
    uint32_t cmd_tag;
    uint8_t target_mac[6];
    char peripheral_hint[VF_BEAN_PERIPHERAL_HINT_CAP];
    size_t payload_len;
} VfBeanTransportCmd;

/** Status and session synchronization projection returned by `vf_bean_drive_session` and `vf_bean_get_status`. */
typedef struct VfBeanDriveOutcome {
    uint32_t phase_tag;
    int32_t bean_battery_pct;
    int32_t case_battery_pct;
    bool bean_charging;
    bool case_charging;
    bool hot_mic_standby;
    bool bean_capturing_audio;
    bool button_start_requested;
    bool button_commit_requested;
    bool stream_lost;
    char paired_mac_utf8[VF_BEAN_MAC_UTF8_CAP];
    char firmware_utf8[VF_BEAN_FIRMWARE_UTF8_CAP];
    char status_utf8[VF_BEAN_STATUS_UTF8_CAP];
} VfBeanDriveOutcome;

/** Creates a `VfBeanHandle` backed by `bean_pairing_v1.json` in `storage_dir_utf8` (auto-default when `NULL` or empty). */
int32_t vf_bean_create(
    const char *storage_dir_utf8,
    VfBeanHandle **out_handle
);

/** Destroys `handle` (`NULL`-safe). */
void vf_bean_destroy(VfBeanHandle *handle);

/** Starts an 8-second one-click BLE scan to pair with the strongest nearby Anker Soundcore Work (`D3200`). */
int32_t vf_bean_pair_one_click(
    VfBeanHandle *handle,
    uint64_t now_ms
);

/** Unpairs the stored `D3200`, removes `bean_pairing_v1.json`, and disconnects any active BLE link. */
int32_t vf_bean_unpair(
    VfBeanHandle *handle,
    uint64_t now_ms
);

/** Enables or disables `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle). */
int32_t vf_bean_set_hot_mic_standby(
    VfBeanHandle *handle,
    bool enabled,
    uint64_t now_ms
);

/** Imports `d3200-auth.json` or `BeanBindingCredentials` UTF-8 JSON (`accountId` + 64-char `bindingKeyHex`). */
int32_t vf_bean_import_credentials_json(
    VfBeanHandle *handle,
    const char *json_utf8,
    size_t json_len,
    uint64_t now_ms
);

/** Delivers a BLE scan discovery callback (`mfr_ptr` carries combined `[company_id_le_2B || payload]` bytes). */
int32_t vf_bean_on_discovered(
    VfBeanHandle *handle,
    const char *peripheral_id_utf8,
    const char *local_name_utf8,
    int16_t rssi,
    bool service_matched,
    const uint8_t *mfr_ptr,
    size_t mfr_len,
    uint64_t now_ms
);

/** Notifies that BLE GATT characteristics (`00007777` write and `00008888` notify) are ready. */
int32_t vf_bean_on_connected(
    VfBeanHandle *handle,
    const char *peripheral_id_utf8,
    size_t max_write_len,
    uint64_t now_ms
);

/** Updates the negotiated GATT maximum write payload length (`MTU - 3`). */
int32_t vf_bean_on_mtu_updated(
    VfBeanHandle *handle,
    size_t max_write_len,
    uint64_t now_ms
);

/** Notifies that the BLE GATT link disconnected. */
int32_t vf_bean_on_disconnected(
    VfBeanHandle *handle,
    uint64_t now_ms
);

/** Feeds raw BLE GATT notification bytes received from characteristic `00008888-...`. */
int32_t vf_bean_on_gatt_notify(
    VfBeanHandle *handle,
    const uint8_t *bytes_ptr,
    size_t bytes_len,
    uint64_t now_ms
);

/** Polls the next queued BLE transport command (`VF_BEAN_CMD_NONE` when empty). */
int32_t vf_bean_poll_transport_cmd(
    VfBeanHandle *handle,
    VfBeanTransportCmd *out_cmd,
    uint8_t *out_payload_buf,
    size_t payload_cap
);

/** Advances `D3200` timers, synchronizes capture intent, and pumps `16 kHz` conditioned PCM into `session`. */
int32_t vf_bean_drive_session(
    VfBeanHandle *handle,
    VfSessionHandle *session,
    bool host_wants_capture,
    uint64_t now_ms,
    VfBeanDriveOutcome *out_outcome
);

/** Reads a non-mutating snapshot of current `D3200` pairing, battery, and phase state into `*out_outcome`. */
int32_t vf_bean_get_status(
    const VfBeanHandle *handle,
    VfBeanDriveOutcome *out_outcome
);

/** Runtime ASR model selection tags for Debug Inspector overrides (`0..=6`). */
enum VfAsrModelTag {
    VF_ASR_MODEL_AUTO = 0,
    VF_ASR_MODEL_COREML_SENSE_VOICE_ANE = 1,
    VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8 = 2,
    VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL = 3,
    VF_ASR_MODEL_APPLE_ON_DEVICE_SPEECH = 4,
    VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8 = 5,
    VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8 = 6
};

/** Runtime neural Qwen SLM polish mode tags (`0..=3`). */
enum VfQwenModeTag {
    VF_QWEN_MODE_AUTO = 0,
    VF_QWEN_MODE_FORCE_ON = 1,
    VF_QWEN_MODE_OFF_DETERMINISTIC = 2,
    VF_QWEN_MODE_BYPASS_RAW = 3
};

/** Runtime neural Qwen SLM backend and parameter scale selection tags (`0..=5`). */
enum VfQwenBackendTag {
    VF_QWEN_BACKEND_AUTO = 0,
    VF_QWEN_BACKEND_COREML_ANE = 1,
    VF_QWEN_BACKEND_NCNN_INT8 = 2,
    VF_QWEN_BACKEND_COREML_QWEN3_4B_ANE = 3,
    VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8 = 4,
    VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8 = 5
};

/** Post-ASR polish tier discriminant tags (`0..=3`). */
enum VfPolishTierTag {
    VF_POLISH_TIER_BYPASS = 0,
    VF_POLISH_TIER_1_DETERMINISTIC = 1,
    VF_POLISH_TIER_2_EDIT_TAGGER = 2,
    VF_POLISH_TIER_3_SLM = 3
};

/** Live Anker Soundcore Work (`D3200`) Opus packet and unconditioned raw PCM debug telemetry. */
typedef struct VfBeanDebugStats {
    bool has_active_file;
    bool has_last_sequence;
    uint32_t active_file_id;
    uint32_t last_sequence;
    uint64_t opus_packets_decoded;
    uint32_t opus_corrupt_packets;
    float raw_rms_dbfs;
    float conditioned_rms_dbfs;
    size_t buffered_raw_samples;
} VfBeanDebugStats;

/** Reads live `D3200` Opus packet counters, active file ID, raw vs conditioned RMS dBFS, and buffered raw sample count. */
int32_t vf_bean_get_debug_stats(
    const VfBeanHandle *handle,
    VfBeanDebugStats *out_stats
);

/** Enables or disables buffering of unconditioned `16 kHz` Opus-decoded raw `D3200` audio samples (`false` during secure fields). */
int32_t vf_bean_set_raw_capture_enabled(
    VfBeanHandle *handle,
    bool enabled
);

/** Returns the number of unconditioned `16 kHz` mono `f32` Anker Bean PCM samples currently buffered. */
size_t vf_bean_raw_utterance_len(const VfBeanHandle *handle);

/** Copies and drains up to `cap_samples` unconditioned `16 kHz` mono `f32` Anker Bean raw samples into `out_pcm_f32`. */
int32_t vf_bean_take_raw_utterance_pcm(
    VfBeanHandle *handle,
    float *out_pcm_f32,
    size_t cap_samples,
    size_t *out_written
);

/** Clears any buffered unconditioned Anker Bean raw PCM samples without copying. */
int32_t vf_bean_clear_raw_utterance(VfBeanHandle *handle);

/** Overrides the active `QwenPolishMode` (`VF_QWEN_MODE_*`) on `handle`. */
int32_t vf_session_set_qwen_polish_mode(
    VfSessionHandle *handle,
    uint32_t qwen_mode_tag
);

/** Returns the active `VfQwenModeTag` configured on `handle` (`VF_QWEN_MODE_AUTO` if `handle` is `NULL`). */
uint32_t vf_session_get_qwen_polish_mode(const VfSessionHandle *handle);

/** Switches the active `ncnn` ASR recognizer inside `handle` across `VfAsrModelTag` (`0..=6`). */
int32_t vf_multilingual_asr_set_model_choice(
    VfMultilingualAsrHandle *handle,
    uint32_t asr_model_tag
);

/** Returns the active `VfAsrModelTag` configured on `handle`. */
uint32_t vf_multilingual_asr_get_model_choice(const VfMultilingualAsrHandle *handle);

/** Evaluates `FastPolishEngine` + optional `ncnn Qwen3-0.6B-INT8` under `qwen_mode_tag` for Debug Inspector A/B comparison. */
int32_t vf_ncnn_polish_preview(
    const char *models_dir_utf8,
    const char *raw_utf8,
    size_t raw_len,
    uint32_t profile_tag,
    const char *selected_utf8,
    size_t selected_len,
    uint32_t qwen_mode_tag,
    char *out_polished_utf8,
    size_t out_cap,
    size_t *out_written,
    uint32_t *out_tier_tag,
    uint64_t *out_latency_ms
);

/** Evaluates `FastPolishEngine` + explicit `qwen_backend_tag` (`0.6B`, `2B`, or `4B` `ncnn` SLM) under `qwen_mode_tag`. */
int32_t vf_ncnn_polish_preview_with_backend(
    const char *models_dir_utf8,
    const char *raw_utf8,
    size_t raw_len,
    uint32_t profile_tag,
    const char *selected_utf8,
    size_t selected_len,
    uint32_t qwen_mode_tag,
    uint32_t qwen_backend_tag,
    char *out_polished_utf8,
    size_t out_cap,
    size_t *out_written,
    uint32_t *out_tier_tag,
    uint64_t *out_latency_ms
);

/** Repairs upstream `Tencent/ncnn` 2-GiB 1-byte signed-int alignment overflow and quantizes a BF16 `ncnn` decoder to 64-element block `WQ801` (`18=801`) INT8. */
int32_t vf_ncnn_quantize_bf16_to_wq801(
    const char *in_param_utf8,
    const char *in_bf16_bin_utf8,
    const char *out_param_utf8,
    const char *out_wq801_bin_utf8
);

/** Host-platform ASR callback invoked by desktop evaluation matrix runs for CoreML ANE and Apple Speech targets. */
typedef int32_t (*VfEvalTranscribeAsrFn)(
    void *user_data,
    uint32_t asr_model_tag,
    const float *pcm_16k_f32,
    size_t sample_count,
    const char *hotwords_json_utf8,
    size_t hotwords_json_len,
    char *out_transcript_utf8,
    size_t out_cap,
    size_t *out_written,
    double *out_latency_ms
);

/** Host-platform neural SLM polish callback invoked by desktop evaluation matrix runs for CoreML ANE Qwen targets. */
typedef int32_t (*VfEvalPolishSlmFn)(
    void *user_data,
    uint32_t qwen_backend_tag,
    const char *raw_utf8,
    size_t raw_len,
    uint32_t profile_tag,
    const char *selected_utf8,
    size_t selected_len,
    char *out_polished_utf8,
    size_t out_cap,
    size_t *out_written,
    double *out_latency_ms
);

/** Downward host evaluation callback table bridging macOS Swift `CoreMLANERunner` into `voxflow-eval`. */
typedef struct VfEvalHostBridgeVTable {
    void *user_data;
    VfEvalTranscribeAsrFn transcribe_asr;
    VfEvalPolishSlmFn polish_slm;
} VfEvalHostBridgeVTable;

/** Evaluates a single utterance across an `(ASR x Polish)` JSON specification and writes UTF-8 JSON (`VF_ERR_BUFFER_TOO_SMALL` sets `*out_required_len = len + 1`; `VF_OK` sets `*out_required_len = len`). */
int32_t vf_eval_run_utterance_json(
    const char *request_json_utf8,
    size_t request_json_len,
    const VfEvalHostBridgeVTable *host_bridge,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Evaluates a multi-clip corpus across `(ASR x Polish)`, optionally writes `.svg`/`.html` Pareto artifacts, and writes UTF-8 JSON. */
int32_t vf_eval_run_corpus_json(
    const char *request_json_utf8,
    size_t request_json_len,
    const VfEvalHostBridgeVTable *host_bridge,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Probes a Magpie gateway (`GET /api/hello`, `/models?kind=transcription`, `/models`) and writes `MagpieDiscoveryReport` UTF-8 JSON. */
int32_t vf_eval_discover_magpie_json(
    const char *config_json_utf8,
    size_t config_json_len,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Loads `<state_dir>/debug_workbench.json` (`NULL` or empty `state_dir_utf8` resolves default state directory) into `out_json_utf8`. */
int32_t vf_eval_load_workbench_config_json(
    const char *state_dir_utf8,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Atomically persists `DebugWorkbenchConfig` UTF-8 JSON (`0600`) to `<state_dir>/debug_workbench.json`. */
int32_t vf_eval_save_workbench_config_json(
    const char *state_dir_utf8,
    const char *config_json_utf8,
    size_t config_json_len
);

/** Saves a non-secure dictation feedback case (`dsp_in_16k.flac` + `case.json` + `manifest.jsonl`) and writes `SavedEvalCaseReceipt` UTF-8 JSON. */
int32_t vf_eval_save_feedback_case_json(
    const char *request_json_utf8,
    size_t request_json_len,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Uploads a saved local feedback case directory to a private HuggingFace Dataset repo via `hf` CLI and writes `HfUploadReceipt` UTF-8 JSON. */
int32_t vf_eval_upload_hf_case_json(
    const char *case_dir_utf8,
    const char *repo_override_utf8,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Lists saved non-secure user feedback cases in `<eval_set_dir>/user_cases/` and writes `{"cases":[...]}` UTF-8 JSON. */
int32_t vf_eval_list_cases_json(
    const char *eval_set_dir_utf8,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Recomputes `CER`, `WER`, mixed CJK-Latin `MER`, and `Zero-Edit` in `< 0.1 ms` for live ground-truth editing. */
int32_t vf_eval_score_text_json(
    const char *request_json_utf8,
    size_t request_json_len,
    char *out_json_utf8,
    size_t out_cap,
    size_t *out_required_len
);

/** Renders a `ParetoBenchmarkChart` JSON payload as standalone `.svg` (`metric_tag`: `0..=2`) or interactive `.html`. */
int32_t vf_eval_render_pareto_chart(
    const char *chart_json_utf8,
    size_t chart_json_len,
    uint32_t metric_tag,
    bool as_interactive_html,
    char *out_utf8,
    size_t out_cap,
    size_t *out_required_len
);

#ifdef __cplusplus
}
#endif

#endif
