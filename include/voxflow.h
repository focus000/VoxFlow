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

/** Opaque handle owning a local multilingual `Silero VAD + Bilingual Zipformer + SenseVoiceSmall` engine. */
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

/** Resets streaming Zipformer encoder/decoder state, Silero VAD state, and utterance PCM buffers. */
int32_t vf_multilingual_asr_reset(VfMultilingualAsrHandle *handle);

/** Pushes mono PCM Float32 audio into Bilingual Streaming Zipformer + VAD and writes partial UTF-8 text. */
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

#ifdef __cplusplus
}
#endif

#endif
