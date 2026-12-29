#ifndef VOXFLOW_IOS_SHM_H
#define VOXFLOW_IOS_SHM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** Exact byte size (`256 KB`) of `group.com.voxflow.shared/ipc.shm`. */
#define VF_IOS_SHM_TOTAL_BYTES (256u * 1024u)
#define VF_IOS_SHM_HEADER_BYTES 64u
#define VF_IOS_SHM_WAVEFORM_BYTES 4096u
#define VF_IOS_SHM_TEXT_SLOTS_BYTES 65536u
#define VF_IOS_SHM_PCM_PREROLL_BYTES 184320u
#define VF_IOS_SHM_TELEMETRY_BYTES 8128u

#define VF_IOS_SHM_MAGIC 0x56465348u
#define VF_IOS_SHM_VERSION 1u

#define VF_IOS_WAVEFORM_BARS 9u
#define VF_IOS_WAVEFORM_RING_SLOTS 64u

#define VF_IOS_HOST_BUNDLE_CAP 256u
#define VF_IOS_BEFORE_INPUT_CAP 12288u
#define VF_IOS_AFTER_INPUT_CAP 8192u
#define VF_IOS_SELECTED_TEXT_CAP 11968u

#define VF_IOS_LABEL_CAP 16u
#define VF_IOS_PARTIAL_UTF8_CAP 8192u
#define VF_IOS_RAW_UTF8_CAP 12160u
#define VF_IOS_POLISHED_UTF8_CAP 12288u

#define VF_IOS_PCM_SAMPLE_RATE_HZ 16000u
#define VF_IOS_PCM_PREROLL_SAMPLES_300MS 4800u
#define VF_IOS_PCM_RING_CAPACITY_SAMPLES 46064u

#define VF_IOS_LEXICON_RING_SLOTS 16u
#define VF_IOS_LEXICON_TERM_CAP 232u

/** Shared App Group identifier and Darwin Notification channel names (`< 0.2 ms` kernel wakeup). */
#define VF_IOS_APP_GROUP_ID "group.com.voxflow.shared"
#define VF_IOS_SHM_FILENAME "ipc.shm"
#define VF_IOS_DARWIN_NOTIFY_CMD "com.voxflow.ipc.cmd"
#define VF_IOS_DARWIN_NOTIFY_PARTIAL "com.voxflow.ipc.partial"
#define VF_IOS_DARWIN_NOTIFY_COMMIT "com.voxflow.ipc.commit"
#define VF_IOS_DARWIN_NOTIFY_HEARTBEAT "com.voxflow.ipc.heartbeat"

/** Keyboard Extension -> Containing App command tags. */
enum VfIosIpcCommandTag {
    VF_IOS_CMD_NONE = 0,
    VF_IOS_CMD_TRIGGER_DOWN = 1,
    VF_IOS_CMD_TRIGGER_UP = 2,
    VF_IOS_CMD_SWIPE_UP_LOCK = 3,
    VF_IOS_CMD_DOUBLE_TAP = 4,
    VF_IOS_CMD_CANCEL = 5,
    VF_IOS_CMD_ENTER_COMMIT = 6,
    VF_IOS_CMD_TWO_STAGE_UNDO = 7,
    VF_IOS_CMD_SURROUNDING_EDIT = 8,
    VF_IOS_CMD_TOGGLE_MUTE = 9,
    VF_IOS_CMD_END_SESSION = 10
};

/** Containing App -> Keyboard Extension status bitmask in `VfIosShmHeader.status_flags`. */
enum VfIosShmStatusFlags {
    VF_IOS_FLAG_APP_WARM = (1u << 0),
    VF_IOS_FLAG_MIC_ACTIVE = (1u << 1),
    VF_IOS_FLAG_MIC_MUTED = (1u << 2),
    VF_IOS_FLAG_SECURE_LOCK = (1u << 3),
    VF_IOS_FLAG_HANDS_FREE = (1u << 4),
    VF_IOS_FLAG_ANE_READY = (1u << 5),
    VF_IOS_FLAG_A16_FP16_GUARD = (1u << 6),
    VF_IOS_FLAG_MIC_DISCONNECTED = (1u << 7),
    VF_IOS_FLAG_LIVE_ACTIVITY_ON = (1u << 8),
    VF_IOS_FLAG_BEAN_CONNECTED = (1u << 9)
};

/** UIKit `UIKeyboardType` subset serialized across IPC for `AppContextProfile` detection. */
enum VfIosKeyboardTypeTag {
    VF_IOS_KBTYPE_DEFAULT = 0,
    VF_IOS_KBTYPE_ASCII_CODE = 1,
    VF_IOS_KBTYPE_URL = 2,
    VF_IOS_KBTYPE_EMAIL = 3,
    VF_IOS_KBTYPE_TWITTER_CHAT = 4,
    VF_IOS_KBTYPE_NUMBERS = 5,
    VF_IOS_KBTYPE_TERMINAL = 6
};

/** Two-Stage Undo state mirrored into `VfIosTranscriptSlot.undo_stage`. */
enum VfIosUndoStageTag {
    VF_IOS_UNDO_NONE = 0,
    VF_IOS_UNDO_POLISHED_ACTIVE = 1,
    VF_IOS_UNDO_REVERTED_TO_RAW = 2
};

/** Non-blocking notice tags mirrored into `VfIosTranscriptSlot.notice_code`. */
enum VfIosNoticeTag {
    VF_IOS_NOTICE_NONE = 0,
    VF_IOS_NOTICE_MIC_DISCONNECTED_RESCUED = 1,
    VF_IOS_NOTICE_CLIPBOARD_FALLBACK = 2,
    VF_IOS_NOTICE_SECURE_FIELD_SHIELD = 3
};

/** Return codes for `vf_ios_shm_*` SeqLock readers and writers. */
enum VfIosShmStatus {
    VF_IOS_SHM_OK = 0,
    VF_IOS_SHM_BUSY = 1,
    VF_IOS_SHM_ERR_INVALID = -1,
    VF_IOS_SHM_ERR_IO = -2,
    VF_IOS_SHM_ERR_CORRUPT = -3
};

/** `64 B` cache-line aligned atomic `SeqLock` header at byte offset `0`. */
typedef struct VfIosShmHeader {
    uint32_t magic;
    uint32_t version;
    uint32_t kb_seq;
    uint32_t kb_cmd_tag;
    uint64_t kb_cmd_gen;
    uint32_t app_wave_seq;
    uint32_t app_text_seq;
    uint32_t state_tag;
    uint32_t status_flags;
    uint64_t active_session_id;
    uint64_t heartbeat_ns;
    uint64_t kb_timestamp_ms;
} VfIosShmHeader;

/** `64 B` 60/120Hz 9-bar perceptual waveform + dBFS snapshot. */
typedef struct VfIosWaveformFrame {
    uint64_t frame_seq;
    uint64_t session_id;
    uint64_t elapsed_ms;
    float rms_dbfs;
    float bars[VF_IOS_WAVEFORM_BARS];
} VfIosWaveformFrame;

/** `4 KB` (`4,096 B`) waveform ring (`slots[0]` = latest SeqLock snapshot, `slots[1..63]` = 120Hz history). */
typedef struct VfIosWaveformRegion {
    VfIosWaveformFrame slots[VF_IOS_WAVEFORM_RING_SLOTS];
} VfIosWaveformRegion;

/** `32 KB` (`32,768 B`) Keyboard -> App active field context & command payload (`kb_seq`). */
typedef struct VfIosFieldContextSlot {
    uint64_t cmd_gen;
    uint64_t timestamp_ms;
    uint32_t cmd_tag;
    uint32_t keyboard_type;
    uint32_t profile_tag;
    uint32_t chinese_script_tag;
    uint8_t is_secure_text_entry;
    uint8_t supports_marked_text;
    uint8_t has_full_access;
    uint8_t reserved_flags;
    uint32_t before_len;
    uint32_t after_len;
    uint32_t selected_len;
    uint32_t host_bundle_len;
    uint32_t payload_crc32;
    uint64_t reserved_u64;
    char host_bundle_utf8[VF_IOS_HOST_BUNDLE_CAP];
    char before_input_utf8[VF_IOS_BEFORE_INPUT_CAP];
    char after_input_utf8[VF_IOS_AFTER_INPUT_CAP];
    char selected_text_utf8[VF_IOS_SELECTED_TEXT_CAP];
} VfIosFieldContextSlot;

/** `32 KB` (`32,768 B`) App -> Keyboard streaming ghost partial & final polished commit payload (`app_text_seq`). */
typedef struct VfIosTranscriptSlot {
    uint64_t session_id;
    uint64_t commit_gen;
    uint64_t partial_gen;
    uint32_t state_tag;
    uint32_t trigger_mode;
    uint32_t signal_tag;
    uint32_t context_badge_tag;
    uint32_t partial_len;
    uint32_t raw_transcript_len;
    uint32_t polished_commit_len;
    uint8_t undo_stage;
    uint8_t replace_selection;
    uint8_t secure_lock;
    uint8_t notice_code;
    uint32_t payload_crc32;
    uint32_t reserved_u32;
    char badge_label[VF_IOS_LABEL_CAP];
    char elapsed_label[VF_IOS_LABEL_CAP];
    uint8_t reserved_pad[32];
    char partial_utf8[VF_IOS_PARTIAL_UTF8_CAP];
    char raw_transcript_utf8[VF_IOS_RAW_UTF8_CAP];
    char polished_commit_utf8[VF_IOS_POLISHED_UTF8_CAP];
} VfIosTranscriptSlot;

/** `64 KB` (`65,536 B`) combined UTF-8 field context + streaming partial + commit slots. */
typedef struct VfIosTextSlotsRegion {
    VfIosFieldContextSlot field_context;
    VfIosTranscriptSlot transcript;
} VfIosTextSlotsRegion;

/** `180 KB` (`184,320 B`) 16 kHz mono `f32` PCM pre-roll & audio handoff ring. */
typedef struct VfIosPcmPreRollRegion {
    uint64_t write_cursor;
    uint64_t last_capture_ns;
    uint32_t sample_rate_hz;
    uint32_t capacity_samples;
    uint32_t preroll_window_samples;
    uint32_t route_kind;
    uint8_t reserved_pad[32];
    float pcm_samples[VF_IOS_PCM_RING_CAPACITY_SAMPLES];
} VfIosPcmPreRollRegion;

/** `480 B` implicit `UserLexicon` post-commit diff record. */
typedef struct VfIosLexiconEntrySlot {
    uint64_t seq;
    uint32_t original_len;
    uint32_t corrected_len;
    char original_utf8[VF_IOS_LEXICON_TERM_CAP];
    char corrected_utf8[VF_IOS_LEXICON_TERM_CAP];
} VfIosLexiconEntrySlot;

/** `8,128 B` latency telemetry & implicit `UserLexicon` SPSC observation slab completing `256 KB`. */
typedef struct VfIosTelemetrySlabRegion {
    uint64_t lexicon_write_idx;
    uint64_t lexicon_read_idx;
    uint64_t extension_dirty_bytes;
    uint64_t app_resident_bytes;
    uint32_t last_vad_us;
    uint32_t last_stream_ane_us;
    uint32_t last_final_ane_us;
    uint32_t last_polish_ane_us;
    uint32_t last_ipc_wake_us;
    uint32_t a16_erratum_guard_active;
    uint64_t total_commits;
    uint8_t reserved_metrics[384];
    VfIosLexiconEntrySlot lexicon_ring[VF_IOS_LEXICON_RING_SLOTS];
} VfIosTelemetrySlabRegion;

/** Exact `256 KB` (`262,144 B`) memory-mapped layout of `group.com.voxflow.shared/ipc.shm`. */
typedef struct VfIosShmLayout {
    VfIosShmHeader header;
    VfIosWaveformRegion waveform;
    VfIosTextSlotsRegion text_slots;
    VfIosPcmPreRollRegion pcm_preroll;
    VfIosTelemetrySlabRegion telemetry;
} VfIosShmLayout;

#if defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L)
_Static_assert(sizeof(VfIosShmHeader) == VF_IOS_SHM_HEADER_BYTES, "VfIosShmHeader must be 64B");
_Static_assert(sizeof(VfIosWaveformFrame) == 64u, "VfIosWaveformFrame must be 64B");
_Static_assert(sizeof(VfIosWaveformRegion) == VF_IOS_SHM_WAVEFORM_BYTES, "VfIosWaveformRegion must be 4KB");
_Static_assert(sizeof(VfIosFieldContextSlot) == 32768u, "VfIosFieldContextSlot must be 32KB");
_Static_assert(sizeof(VfIosTranscriptSlot) == 32768u, "VfIosTranscriptSlot must be 32KB");
_Static_assert(sizeof(VfIosTextSlotsRegion) == VF_IOS_SHM_TEXT_SLOTS_BYTES, "VfIosTextSlotsRegion must be 64KB");
_Static_assert(sizeof(VfIosPcmPreRollRegion) == VF_IOS_SHM_PCM_PREROLL_BYTES, "VfIosPcmPreRollRegion must be 180KB");
_Static_assert(sizeof(VfIosLexiconEntrySlot) == 480u, "VfIosLexiconEntrySlot must be 480B");
_Static_assert(sizeof(VfIosTelemetrySlabRegion) == VF_IOS_SHM_TELEMETRY_BYTES, "VfIosTelemetrySlabRegion must be 8128B");
_Static_assert(sizeof(VfIosShmLayout) == VF_IOS_SHM_TOTAL_BYTES, "VfIosShmLayout must equal exact 256KB");
#endif

/** Borrowed input descriptor for Keyboard -> App command & active field context writes. */
typedef struct VfIosFieldContextInput {
    uint64_t timestamp_ms;
    uint32_t cmd_tag;
    uint32_t keyboard_type;
    uint32_t profile_tag;
    uint32_t chinese_script_tag;
    bool is_secure_text_entry;
    bool supports_marked_text;
    bool has_full_access;
    const char *host_bundle_utf8;
    size_t host_bundle_len;
    const char *before_input_utf8;
    size_t before_input_len;
    const char *after_input_utf8;
    size_t after_input_len;
    const char *selected_text_utf8;
    size_t selected_text_len;
} VfIosFieldContextInput;

/** Borrowed input descriptor for App -> Keyboard partial, commit, and undo updates. */
typedef struct VfIosTranscriptInput {
    uint64_t session_id;
    bool is_new_commit;
    bool is_new_partial;
    uint32_t state_tag;
    uint32_t trigger_mode;
    uint32_t signal_tag;
    uint32_t context_badge_tag;
    uint8_t undo_stage;
    bool replace_selection;
    bool secure_lock;
    uint8_t notice_code;
    const char *badge_label;
    const char *elapsed_label;
    const char *partial_utf8;
    size_t partial_len;
    const char *raw_transcript_utf8;
    size_t raw_transcript_len;
    const char *polished_commit_utf8;
    size_t polished_commit_len;
} VfIosTranscriptInput;

/** Optional custom notification hook used on non-Darwin POSIX hosts or unit tests. */
typedef void (*VfIosNotifyHookFn)(void *user_data, const char *channel_name);

/** Handle owning a `MAP_SHARED` mapping of the `256 KB` `ipc.shm` slab. */
typedef struct VfIosShmRegion {
    VfIosShmLayout *layout;
    size_t mapped_bytes;
    int fd;
    VfIosNotifyHookFn notify_hook;
    void *notify_user_data;
} VfIosShmRegion;

/** Opens or creates `shm_path`, sizes it to `256 KB`, maps `MAP_SHARED`, and initializes header atomically. */
int32_t vf_ios_shm_open(VfIosShmRegion *out_region, const char *shm_path, bool create_if_missing);

/** Unmaps and closes `region` (`NULL`-safe and idempotent). */
void vf_ios_shm_close(VfIosShmRegion *region);

/** Registers an optional notification hook overriding or supplementing Darwin notifications. */
void vf_ios_shm_set_notify_hook(VfIosShmRegion *region, VfIosNotifyHookFn hook, void *user_data);

/** Posts a `< 0.2 ms` Darwin Notification (`CFNotificationCenterGetDarwinNotifyCenter`) or registered hook. */
void vf_ios_shm_post_notification(const VfIosShmRegion *region, const char *channel_name);

/** Returns monotonic clock nanoseconds (`CLOCK_MONOTONIC`). */
uint64_t vf_ios_monotonic_ns(void);

/** Computes IEEE 802.3 CRC-32 over `[data, data + len)`. */
uint32_t vf_ios_crc32(const void *data, size_t len);

/** Copies up to `dst_cap - 1` bytes of valid UTF-8 without splitting multi-byte codepoints; NUL-terminates `dst`. */
size_t vf_ios_utf8_safe_copy(char *dst, size_t dst_cap, const char *src, size_t src_len);

/** Updates Containing App heartbeat, `VfSessionStateTag`, `SessionId`, and status flags (`App` single writer). */
void vf_ios_shm_write_app_heartbeat(
    VfIosShmRegion *region,
    uint32_t state_tag,
    uint32_t status_flags,
    uint64_t active_session_id,
    uint64_t now_ns
);

/** Returns `true` if `VF_IOS_FLAG_APP_WARM` is set and heartbeat age is within `max_stale_ns`. */
bool vf_ios_shm_is_app_warm(const VfIosShmRegion *region, uint64_t now_ns, uint64_t max_stale_ns);

/** Publishes a 60/120Hz 9-bar waveform snapshot under `app_wave_seq` SeqLock (`App` single writer). */
int32_t vf_ios_shm_write_waveform(VfIosShmRegion *region, const VfIosWaveformFrame *frame);

/** Reads the latest 9-bar waveform snapshot without tearing (`0` = success, `< 0` = exhausted retries). */
int32_t vf_ios_shm_read_waveform(
    const VfIosShmRegion *region,
    VfIosWaveformFrame *out_frame,
    uint32_t max_retries
);

/** Publishes Keyboard -> App command & surrounding editor context under `kb_seq` SeqLock (`Keyboard` single writer). */
int32_t vf_ios_shm_write_field_context(
    VfIosShmRegion *region,
    const VfIosFieldContextInput *input,
    uint64_t *out_cmd_gen
);

/** Reads Keyboard -> App command & surrounding editor context without tearing (`0` = success, verifies CRC32). */
int32_t vf_ios_shm_read_field_context(
    const VfIosShmRegion *region,
    VfIosFieldContextSlot *out_slot,
    uint32_t max_retries
);

/** Publishes App -> Keyboard ghost partial, raw transcript, and polished commit under `app_text_seq` SeqLock. */
int32_t vf_ios_shm_write_transcript(
    VfIosShmRegion *region,
    const VfIosTranscriptInput *input,
    uint64_t *out_partial_gen,
    uint64_t *out_commit_gen
);

/** Reads App -> Keyboard ghost partial & commit slot without tearing (`0` = success, verifies CRC32). */
int32_t vf_ios_shm_read_transcript(
    const VfIosShmRegion *region,
    VfIosTranscriptSlot *out_slot,
    uint32_t max_retries
);

/** Appends 16 kHz `f32` PCM frames into the `180 KB` lock-free circular pre-roll ring (`App` audio writer). */
int32_t vf_ios_shm_push_preroll_pcm(
    VfIosShmRegion *region,
    const float *samples,
    size_t sample_count,
    uint32_t route_kind,
    uint64_t now_ns
);

/** Copies up to the most recent `max_samples` (`300 ms` = `4,800` samples) from the pre-roll ring. */
size_t vf_ios_shm_read_preroll_pcm(
    const VfIosShmRegion *region,
    float *out_samples,
    size_t max_samples
);

/** Enqueues an implicit post-commit `(original -> corrected)` user edit observation (`Keyboard` writer, suppressed if secure). */
int32_t vf_ios_shm_push_lexicon_edit(
    VfIosShmRegion *region,
    bool is_secure_field,
    const char *original_utf8,
    size_t original_len,
    const char *corrected_utf8,
    size_t corrected_len
);

/** Pops the oldest pending `(original -> corrected)` user edit observation (`App` reader; `1` = popped, `0` = empty). */
int32_t vf_ios_shm_pop_lexicon_edit(
    VfIosShmRegion *region,
    VfIosLexiconEntrySlot *out_entry
);

/** Records extension dirty RAM footprint (`TASK_VM_INFO.phys_footprint`) for Jetsam `< 24 MB` telemetry. */
void vf_ios_shm_record_extension_dirty_bytes(VfIosShmRegion *region, uint64_t dirty_bytes);

/** Reads extension dirty RAM footprint reported in `ipc.shm`. */
uint64_t vf_ios_shm_read_extension_dirty_bytes(const VfIosShmRegion *region);

/** Queries the calling process's dirty resident footprint (`TASK_VM_INFO.phys_footprint`) on Apple platforms. */
uint64_t vf_ios_current_phys_footprint_bytes(void);

static inline const char *vf_ios_field_context_before_ptr(const VfIosFieldContextSlot *slot) {
    return slot != NULL ? slot->before_input_utf8 : NULL;
}

static inline const char *vf_ios_field_context_after_ptr(const VfIosFieldContextSlot *slot) {
    return slot != NULL ? slot->after_input_utf8 : NULL;
}

static inline const char *vf_ios_field_context_selected_ptr(const VfIosFieldContextSlot *slot) {
    return slot != NULL ? slot->selected_text_utf8 : NULL;
}

static inline const char *vf_ios_transcript_partial_ptr(const VfIosTranscriptSlot *slot) {
    return slot != NULL ? slot->partial_utf8 : NULL;
}

static inline const char *vf_ios_transcript_raw_ptr(const VfIosTranscriptSlot *slot) {
    return slot != NULL ? slot->raw_transcript_utf8 : NULL;
}

static inline const char *vf_ios_transcript_polished_ptr(const VfIosTranscriptSlot *slot) {
    return slot != NULL ? slot->polished_commit_utf8 : NULL;
}

#ifdef __cplusplus
}
#endif

#endif
