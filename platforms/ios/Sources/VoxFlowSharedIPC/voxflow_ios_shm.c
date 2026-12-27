#define _POSIX_C_SOURCE 200809L

#include "include/voxflow_ios_shm.h"

#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#if defined(__APPLE__)
#include <CoreFoundation/CoreFoundation.h>
#include <mach/mach.h>
#endif

#define VF_IOS_SHM_MAGIC_INIT_LOCK 0x56465347u

static inline void vf_cpu_relax(void) {
#if defined(__x86_64__) || defined(__i386__)
    __builtin_ia32_pause();
#elif defined(__aarch64__)
    __asm__ __volatile__("yield" ::: "memory");
#else
    __atomic_signal_fence(__ATOMIC_SEQ_CST);
#endif
}

static inline void vf_shm_store_bytes_relaxed(void *dst, const void *src, size_t len) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    size_t i = 0;
    if ((((uintptr_t)d) & 7u) == 0u) {
        for (; i + 8u <= len; i += 8u) {
            uint64_t word = 0;
            memcpy(&word, s + i, sizeof(word));
            __atomic_store_n((uint64_t *)(void *)(d + i), word, __ATOMIC_RELAXED);
        }
    }
    for (; i < len; ++i) {
        __atomic_store_n(&d[i], s[i], __ATOMIC_RELAXED);
    }
}

#if defined(__SANITIZE_THREAD__)
#define VF_SHM_LOAD_ORDER __ATOMIC_ACQUIRE
#define VF_SHM_READ_FENCE() ((void)0)
#else
#define VF_SHM_LOAD_ORDER __ATOMIC_RELAXED
#define VF_SHM_READ_FENCE() __atomic_thread_fence(__ATOMIC_ACQUIRE)
#endif

static inline void vf_shm_load_bytes_relaxed(void *dst, const void *src, size_t len) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    size_t i = 0;
    if ((((uintptr_t)s) & 7u) == 0u) {
        for (; i + 8u <= len; i += 8u) {
            uint64_t word = __atomic_load_n((const uint64_t *)(const void *)(s + i), VF_SHM_LOAD_ORDER);
            memcpy(d + i, &word, sizeof(word));
        }
    }
    for (; i < len; ++i) {
        d[i] = __atomic_load_n(&s[i], VF_SHM_LOAD_ORDER);
    }
}

static uint32_t vf_crc32_update(uint32_t crc, const void *data, size_t len) {
    static const uint32_t kNibbleTable[16] = {
        0x00000000u, 0x1DB71064u, 0x3B6E20C8u, 0x26D930ACu,
        0x76DC4190u, 0x6B6B51F4u, 0x4DB26158u, 0x5005713Cu,
        0xEDB88320u, 0xF00F9344u, 0xD6D6A3E8u, 0xCB61B38Cu,
        0x9B64C2B0u, 0x86D3D2D4u, 0xA00AE278u, 0xBDBDF21Cu
    };
    const uint8_t *bytes = (const uint8_t *)data;
    uint32_t c = ~crc;
    for (size_t i = 0; i < len; ++i) {
        uint8_t b = bytes[i];
        c = kNibbleTable[(c ^ b) & 0x0Fu] ^ (c >> 4u);
        c = kNibbleTable[(c ^ (b >> 4u)) & 0x0Fu] ^ (c >> 4u);
    }
    return ~c;
}

uint32_t vf_ios_crc32(const void *data, size_t len) {
    if (data == NULL || len == 0u) {
        return 0u;
    }
    return vf_crc32_update(0u, data, len);
}

size_t vf_ios_utf8_safe_copy(char *dst, size_t dst_cap, const char *src, size_t src_len) {
    if (dst == NULL || dst_cap == 0u) {
        return 0u;
    }
    if (src == NULL || src_len == 0u || dst_cap == 1u) {
        dst[0] = '\0';
        return 0u;
    }
    size_t copy_len = src_len;
    if (copy_len >= dst_cap) {
        copy_len = dst_cap - 1u;
        while (copy_len > 0u && (((uint8_t)src[copy_len] & 0xC0u) == 0x80u)) {
            --copy_len;
        }
    }
    if (copy_len > 0u) {
        memcpy(dst, src, copy_len);
    }
    dst[copy_len] = '\0';
    return copy_len;
}

uint64_t vf_ios_monotonic_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0u;
    }
    return ((uint64_t)ts.tv_sec * 1000000000ull) + (uint64_t)ts.tv_nsec;
}

int32_t vf_ios_shm_open(VfIosShmRegion *out_region, const char *shm_path, bool create_if_missing) {
    if (out_region == NULL || shm_path == NULL || shm_path[0] == '\0') {
        return -1;
    }
    memset(out_region, 0, sizeof(*out_region));
    out_region->fd = -1;

    int open_flags = O_RDWR | (create_if_missing ? O_CREAT : 0);
#if defined(O_CLOEXEC)
    open_flags |= O_CLOEXEC;
#endif
    int fd = open(shm_path, open_flags, 0600);
    if (fd < 0) {
        return -2;
    }
#if !defined(O_CLOEXEC) && defined(F_SETFD) && defined(FD_CLOEXEC)
    (void)fcntl(fd, F_SETFD, FD_CLOEXEC);
#endif

    struct stat st;
    if (fstat(fd, &st) != 0) {
        close(fd);
        return -3;
    }
    if ((size_t)st.st_size < VF_IOS_SHM_TOTAL_BYTES) {
        if (!create_if_missing || ftruncate(fd, (off_t)VF_IOS_SHM_TOTAL_BYTES) != 0) {
            close(fd);
            return -4;
        }
    }

    void *mapped = mmap(NULL, VF_IOS_SHM_TOTAL_BYTES, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (mapped == MAP_FAILED) {
        close(fd);
        return -5;
    }

    VfIosShmLayout *layout = (VfIosShmLayout *)mapped;
    uint32_t magic = __atomic_load_n(&layout->header.magic, __ATOMIC_ACQUIRE);
    if (magic != VF_IOS_SHM_MAGIC) {
        uint32_t expected = 0u;
        if (__atomic_compare_exchange_n(
                &layout->header.magic,
                &expected,
                VF_IOS_SHM_MAGIC_INIT_LOCK,
                false,
                __ATOMIC_ACQ_REL,
                __ATOMIC_ACQUIRE)) {
            __atomic_store_n(&layout->header.version, VF_IOS_SHM_VERSION, __ATOMIC_RELAXED);
            __atomic_store_n(&layout->pcm_preroll.sample_rate_hz, VF_IOS_PCM_SAMPLE_RATE_HZ, __ATOMIC_RELAXED);
            __atomic_store_n(&layout->pcm_preroll.capacity_samples, VF_IOS_PCM_RING_CAPACITY_SAMPLES, __ATOMIC_RELAXED);
            __atomic_store_n(&layout->pcm_preroll.preroll_window_samples, VF_IOS_PCM_PREROLL_SAMPLES_300MS, __ATOMIC_RELAXED);
            __atomic_store_n(&layout->header.magic, VF_IOS_SHM_MAGIC, __ATOMIC_RELEASE);
        } else {
            for (uint32_t spin = 0; spin < 100000u; ++spin) {
                magic = __atomic_load_n(&layout->header.magic, __ATOMIC_ACQUIRE);
                if (magic == VF_IOS_SHM_MAGIC) {
                    break;
                }
                vf_cpu_relax();
            }
            if (magic != VF_IOS_SHM_MAGIC) {
                munmap(mapped, VF_IOS_SHM_TOTAL_BYTES);
                close(fd);
                return -6;
            }
        }
    }

    if (__atomic_load_n(&layout->header.version, __ATOMIC_RELAXED) != VF_IOS_SHM_VERSION) {
        munmap(mapped, VF_IOS_SHM_TOTAL_BYTES);
        close(fd);
        return -7;
    }

    out_region->layout = layout;
    out_region->mapped_bytes = VF_IOS_SHM_TOTAL_BYTES;
    out_region->fd = fd;
    return 0;
}

void vf_ios_shm_close(VfIosShmRegion *region) {
    if (region == NULL) {
        return;
    }
    if (region->layout != NULL && region->mapped_bytes > 0u) {
        munmap(region->layout, region->mapped_bytes);
    }
    if (region->fd >= 0) {
        close(region->fd);
    }
    region->layout = NULL;
    region->mapped_bytes = 0u;
    region->fd = -1;
    region->notify_hook = NULL;
    region->notify_user_data = NULL;
}

void vf_ios_shm_set_notify_hook(VfIosShmRegion *region, VfIosNotifyHookFn hook, void *user_data) {
    if (region == NULL) {
        return;
    }
    region->notify_hook = hook;
    region->notify_user_data = user_data;
}

void vf_ios_shm_post_notification(const VfIosShmRegion *region, const char *channel_name) {
    if (channel_name == NULL || channel_name[0] == '\0') {
        return;
    }
    if (region != NULL && region->notify_hook != NULL) {
        region->notify_hook(region->notify_user_data, channel_name);
    }
#if defined(__APPLE__)
    /* Darwin Notify Center delivers coalesced kernel notifications across App Group processes in < 0.2 ms. */
    CFStringRef cf_name = CFStringCreateWithCString(kCFAllocatorDefault, channel_name, kCFStringEncodingUTF8);
    if (cf_name != NULL) {
        CFNotificationCenterPostNotification(
            CFNotificationCenterGetDarwinNotifyCenter(),
            cf_name,
            NULL,
            NULL,
            true
        );
        CFRelease(cf_name);
    }
#endif
}

void vf_ios_shm_write_app_heartbeat(
    VfIosShmRegion *region,
    uint32_t state_tag,
    uint32_t status_flags,
    uint64_t active_session_id,
    uint64_t now_ns
) {
    if (region == NULL || region->layout == NULL) {
        return;
    }
    VfIosShmHeader *hdr = &region->layout->header;
    __atomic_store_n(&hdr->state_tag, state_tag, __ATOMIC_RELAXED);
    __atomic_store_n(&hdr->active_session_id, active_session_id, __ATOMIC_RELAXED);
    __atomic_store_n(&hdr->status_flags, status_flags, __ATOMIC_RELEASE);
    __atomic_store_n(&hdr->heartbeat_ns, now_ns, __ATOMIC_RELEASE);
}

bool vf_ios_shm_is_app_warm(const VfIosShmRegion *region, uint64_t now_ns, uint64_t max_stale_ns) {
    if (region == NULL || region->layout == NULL) {
        return false;
    }
    const VfIosShmHeader *hdr = &region->layout->header;
    uint32_t flags = __atomic_load_n(&hdr->status_flags, __ATOMIC_ACQUIRE);
    if ((flags & VF_IOS_FLAG_APP_WARM) == 0u) {
        return false;
    }
    uint64_t hb = __atomic_load_n(&hdr->heartbeat_ns, __ATOMIC_ACQUIRE);
    if (hb == 0u || now_ns < hb) {
        return hb != 0u;
    }
    return (now_ns - hb) <= max_stale_ns;
}

int32_t vf_ios_shm_write_waveform(VfIosShmRegion *region, const VfIosWaveformFrame *frame) {
    if (region == NULL || region->layout == NULL || frame == NULL) {
        return -1;
    }
    VfIosShmHeader *hdr = &region->layout->header;
    VfIosWaveformRegion *wave = &region->layout->waveform;

    uint32_t seq = __atomic_load_n(&hdr->app_wave_seq, __ATOMIC_RELAXED);
    uint64_t next_frame_seq = ((uint64_t)(seq >> 1u)) + 1ull;

    VfIosWaveformFrame local = *frame;
    local.frame_seq = next_frame_seq;
    for (size_t i = 0; i < VF_IOS_WAVEFORM_BARS; ++i) {
        if (local.bars[i] < 0.0f) {
            local.bars[i] = 0.0f;
        } else if (local.bars[i] > 1.0f) {
            local.bars[i] = 1.0f;
        }
    }

    /* ARMv8/x86_64 SeqLock write protocol: ACQ_REL odd increment prevents payload stores hoisting above odd seq. */
    uint32_t prev_seq = __atomic_fetch_add(&hdr->app_wave_seq, 1u, __ATOMIC_ACQ_REL);
    (void)prev_seq;

    vf_shm_store_bytes_relaxed(&wave->slots[0], &local, sizeof(local));
    size_t ring_idx = (size_t)((next_frame_seq % (VF_IOS_WAVEFORM_RING_SLOTS - 1u)) + 1u);
    vf_shm_store_bytes_relaxed(&wave->slots[ring_idx], &local, sizeof(local));

    __atomic_store_n(&hdr->app_wave_seq, seq + 2u, __ATOMIC_RELEASE);
    return 0;
}

int32_t vf_ios_shm_read_waveform(
    const VfIosShmRegion *region,
    VfIosWaveformFrame *out_frame,
    uint32_t max_retries
) {
    if (region == NULL || region->layout == NULL || out_frame == NULL) {
        return -1;
    }
    const VfIosShmHeader *hdr = &region->layout->header;
    const VfIosWaveformRegion *wave = &region->layout->waveform;
    uint32_t limit = max_retries == 0u ? 1024u : max_retries;

    for (uint32_t attempt = 0; attempt < limit; ++attempt) {
        uint32_t s1 = __atomic_load_n(&hdr->app_wave_seq, __ATOMIC_ACQUIRE);
        if ((s1 & 1u) != 0u) {
            if ((attempt & 63u) == 63u) {
                sched_yield();
            } else {
                vf_cpu_relax();
            }
            continue;
        }
        if (s1 == 0u) {
            memset(out_frame, 0, sizeof(*out_frame));
            return 0;
        }
        vf_shm_load_bytes_relaxed(out_frame, &wave->slots[0], sizeof(*out_frame));
        VF_SHM_READ_FENCE();
        uint32_t s2 = __atomic_load_n(&hdr->app_wave_seq, __ATOMIC_ACQUIRE);
        if (s1 == s2) {
            if (out_frame->frame_seq != (uint64_t)(s1 >> 1u)) {
                return VF_IOS_SHM_ERR_CORRUPT;
            }
            return VF_IOS_SHM_OK;
        }
        vf_cpu_relax();
    }
    return VF_IOS_SHM_BUSY;
}

static uint32_t vf_compute_field_context_crc(
    const VfIosFieldContextSlot *meta,
    const char *host_bundle,
    const char *before_input,
    const char *after_input,
    const char *selected_text
) {
    uint32_t crc = 0u;
    crc = vf_crc32_update(crc, &meta->cmd_gen, sizeof(meta->cmd_gen));
    crc = vf_crc32_update(crc, &meta->timestamp_ms, sizeof(meta->timestamp_ms));
    crc = vf_crc32_update(crc, &meta->cmd_tag, sizeof(meta->cmd_tag));
    crc = vf_crc32_update(crc, &meta->keyboard_type, sizeof(meta->keyboard_type));
    crc = vf_crc32_update(crc, &meta->profile_tag, sizeof(meta->profile_tag));
    crc = vf_crc32_update(crc, &meta->chinese_script_tag, sizeof(meta->chinese_script_tag));
    crc = vf_crc32_update(crc, &meta->is_secure_text_entry, sizeof(meta->is_secure_text_entry));
    crc = vf_crc32_update(crc, &meta->supports_marked_text, sizeof(meta->supports_marked_text));
    crc = vf_crc32_update(crc, &meta->has_full_access, sizeof(meta->has_full_access));
    crc = vf_crc32_update(crc, &meta->before_len, sizeof(meta->before_len));
    crc = vf_crc32_update(crc, &meta->after_len, sizeof(meta->after_len));
    crc = vf_crc32_update(crc, &meta->selected_len, sizeof(meta->selected_len));
    crc = vf_crc32_update(crc, &meta->host_bundle_len, sizeof(meta->host_bundle_len));
    if (meta->host_bundle_len > 0u) {
        crc = vf_crc32_update(crc, host_bundle, meta->host_bundle_len);
    }
    if (meta->before_len > 0u) {
        crc = vf_crc32_update(crc, before_input, meta->before_len);
    }
    if (meta->after_len > 0u) {
        crc = vf_crc32_update(crc, after_input, meta->after_len);
    }
    if (meta->selected_len > 0u) {
        crc = vf_crc32_update(crc, selected_text, meta->selected_len);
    }
    return crc;
}

int32_t vf_ios_shm_write_field_context(
    VfIosShmRegion *region,
    const VfIosFieldContextInput *input,
    uint64_t *out_cmd_gen
) {
    if (region == NULL || region->layout == NULL || input == NULL) {
        return -1;
    }
    VfIosShmHeader *hdr = &region->layout->header;
    VfIosFieldContextSlot *slot = &region->layout->text_slots.field_context;

    char hb_buf[VF_IOS_HOST_BUNDLE_CAP];
    char bf_buf[VF_IOS_BEFORE_INPUT_CAP];
    char af_buf[VF_IOS_AFTER_INPUT_CAP];
    char sl_buf[VF_IOS_SELECTED_TEXT_CAP];

    size_t hb_len = vf_ios_utf8_safe_copy(hb_buf, sizeof(hb_buf), input->host_bundle_utf8, input->host_bundle_len);
    size_t bf_len = vf_ios_utf8_safe_copy(bf_buf, sizeof(bf_buf), input->before_input_utf8, input->before_input_len);
    size_t af_len = vf_ios_utf8_safe_copy(af_buf, sizeof(af_buf), input->after_input_utf8, input->after_input_len);
    size_t sl_len = vf_ios_utf8_safe_copy(sl_buf, sizeof(sl_buf), input->selected_text_utf8, input->selected_text_len);

    uint64_t next_gen = __atomic_load_n(&hdr->kb_cmd_gen, __ATOMIC_RELAXED) + 1ull;

    VfIosFieldContextSlot meta;
    memset(&meta, 0, 64u);
    meta.cmd_gen = next_gen;
    meta.timestamp_ms = input->timestamp_ms;
    meta.cmd_tag = input->cmd_tag;
    meta.keyboard_type = input->keyboard_type;
    meta.profile_tag = input->profile_tag;
    meta.chinese_script_tag = input->chinese_script_tag;
    meta.is_secure_text_entry = input->is_secure_text_entry ? 1u : 0u;
    meta.supports_marked_text = input->supports_marked_text ? 1u : 0u;
    meta.has_full_access = input->has_full_access ? 1u : 0u;
    meta.before_len = (uint32_t)bf_len;
    meta.after_len = (uint32_t)af_len;
    meta.selected_len = (uint32_t)sl_len;
    meta.host_bundle_len = (uint32_t)hb_len;
    meta.payload_crc32 = vf_compute_field_context_crc(&meta, hb_buf, bf_buf, af_buf, sl_buf);

    uint32_t seq = __atomic_fetch_add(&hdr->kb_seq, 1u, __ATOMIC_ACQ_REL);

    vf_shm_store_bytes_relaxed(slot, &meta, 64u);
    vf_shm_store_bytes_relaxed(slot->host_bundle_utf8, hb_buf, hb_len + 1u);
    vf_shm_store_bytes_relaxed(slot->before_input_utf8, bf_buf, bf_len + 1u);
    vf_shm_store_bytes_relaxed(slot->after_input_utf8, af_buf, af_len + 1u);
    vf_shm_store_bytes_relaxed(slot->selected_text_utf8, sl_buf, sl_len + 1u);

    __atomic_store_n(&hdr->kb_cmd_tag, input->cmd_tag, __ATOMIC_RELAXED);
    __atomic_store_n(&hdr->kb_timestamp_ms, input->timestamp_ms, __ATOMIC_RELAXED);
    __atomic_store_n(&hdr->kb_cmd_gen, next_gen, __ATOMIC_RELAXED);

    __atomic_store_n(&hdr->kb_seq, seq + 2u, __ATOMIC_RELEASE);

    if (out_cmd_gen != NULL) {
        *out_cmd_gen = next_gen;
    }
    return 0;
}

int32_t vf_ios_shm_read_field_context(
    const VfIosShmRegion *region,
    VfIosFieldContextSlot *out_slot,
    uint32_t max_retries
) {
    if (region == NULL || region->layout == NULL || out_slot == NULL) {
        return -1;
    }
    const VfIosShmHeader *hdr = &region->layout->header;
    const VfIosFieldContextSlot *slot = &region->layout->text_slots.field_context;
    uint32_t limit = max_retries == 0u ? 1024u : max_retries;

    for (uint32_t attempt = 0; attempt < limit; ++attempt) {
        uint32_t s1 = __atomic_load_n(&hdr->kb_seq, __ATOMIC_ACQUIRE);
        if ((s1 & 1u) != 0u) {
            if ((attempt & 63u) == 63u) {
                sched_yield();
            } else {
                vf_cpu_relax();
            }
            continue;
        }
        if (s1 == 0u) {
            memset(out_slot, 0, sizeof(*out_slot));
            return 0;
        }

        vf_shm_load_bytes_relaxed(out_slot, slot, 64u);
        size_t hb_len = out_slot->host_bundle_len < VF_IOS_HOST_BUNDLE_CAP
            ? out_slot->host_bundle_len
            : (VF_IOS_HOST_BUNDLE_CAP - 1u);
        size_t bf_len = out_slot->before_len < VF_IOS_BEFORE_INPUT_CAP
            ? out_slot->before_len
            : (VF_IOS_BEFORE_INPUT_CAP - 1u);
        size_t af_len = out_slot->after_len < VF_IOS_AFTER_INPUT_CAP
            ? out_slot->after_len
            : (VF_IOS_AFTER_INPUT_CAP - 1u);
        size_t sl_len = out_slot->selected_len < VF_IOS_SELECTED_TEXT_CAP
            ? out_slot->selected_len
            : (VF_IOS_SELECTED_TEXT_CAP - 1u);

        vf_shm_load_bytes_relaxed(out_slot->host_bundle_utf8, slot->host_bundle_utf8, hb_len + 1u);
        vf_shm_load_bytes_relaxed(out_slot->before_input_utf8, slot->before_input_utf8, bf_len + 1u);
        vf_shm_load_bytes_relaxed(out_slot->after_input_utf8, slot->after_input_utf8, af_len + 1u);
        vf_shm_load_bytes_relaxed(out_slot->selected_text_utf8, slot->selected_text_utf8, sl_len + 1u);

        out_slot->host_bundle_utf8[hb_len] = '\0';
        out_slot->before_input_utf8[bf_len] = '\0';
        out_slot->after_input_utf8[af_len] = '\0';
        out_slot->selected_text_utf8[sl_len] = '\0';

        VF_SHM_READ_FENCE();
        uint32_t s2 = __atomic_load_n(&hdr->kb_seq, __ATOMIC_ACQUIRE);
        if (s1 == s2) {
            uint32_t expected_crc = vf_compute_field_context_crc(
                out_slot,
                out_slot->host_bundle_utf8,
                out_slot->before_input_utf8,
                out_slot->after_input_utf8,
                out_slot->selected_text_utf8
            );
            if (expected_crc != out_slot->payload_crc32) {
                return VF_IOS_SHM_ERR_CORRUPT;
            }
            return VF_IOS_SHM_OK;
        }
        vf_cpu_relax();
    }
    return VF_IOS_SHM_BUSY;
}

static uint32_t vf_compute_transcript_crc(
    const VfIosTranscriptSlot *meta,
    const char *partial_utf8,
    const char *raw_utf8,
    const char *polished_utf8
) {
    uint32_t crc = 0u;
    crc = vf_crc32_update(crc, &meta->session_id, sizeof(meta->session_id));
    crc = vf_crc32_update(crc, &meta->commit_gen, sizeof(meta->commit_gen));
    crc = vf_crc32_update(crc, &meta->partial_gen, sizeof(meta->partial_gen));
    crc = vf_crc32_update(crc, &meta->state_tag, sizeof(meta->state_tag));
    crc = vf_crc32_update(crc, &meta->trigger_mode, sizeof(meta->trigger_mode));
    crc = vf_crc32_update(crc, &meta->signal_tag, sizeof(meta->signal_tag));
    crc = vf_crc32_update(crc, &meta->context_badge_tag, sizeof(meta->context_badge_tag));
    crc = vf_crc32_update(crc, &meta->partial_len, sizeof(meta->partial_len));
    crc = vf_crc32_update(crc, &meta->raw_transcript_len, sizeof(meta->raw_transcript_len));
    crc = vf_crc32_update(crc, &meta->polished_commit_len, sizeof(meta->polished_commit_len));
    crc = vf_crc32_update(crc, &meta->undo_stage, sizeof(meta->undo_stage));
    crc = vf_crc32_update(crc, &meta->replace_selection, sizeof(meta->replace_selection));
    crc = vf_crc32_update(crc, &meta->secure_lock, sizeof(meta->secure_lock));
    crc = vf_crc32_update(crc, &meta->notice_code, sizeof(meta->notice_code));
    crc = vf_crc32_update(crc, meta->badge_label, VF_IOS_LABEL_CAP);
    crc = vf_crc32_update(crc, meta->elapsed_label, VF_IOS_LABEL_CAP);
    if (meta->partial_len > 0u) {
        crc = vf_crc32_update(crc, partial_utf8, meta->partial_len);
    }
    if (meta->raw_transcript_len > 0u) {
        crc = vf_crc32_update(crc, raw_utf8, meta->raw_transcript_len);
    }
    if (meta->polished_commit_len > 0u) {
        crc = vf_crc32_update(crc, polished_utf8, meta->polished_commit_len);
    }
    return crc;
}

int32_t vf_ios_shm_write_transcript(
    VfIosShmRegion *region,
    const VfIosTranscriptInput *input,
    uint64_t *out_partial_gen,
    uint64_t *out_commit_gen
) {
    if (region == NULL || region->layout == NULL || input == NULL) {
        return VF_IOS_SHM_ERR_INVALID;
    }
    VfIosShmHeader *hdr = &region->layout->header;
    VfIosTranscriptSlot *slot = &region->layout->text_slots.transcript;

    char pt_buf[VF_IOS_PARTIAL_UTF8_CAP];
    char rw_buf[VF_IOS_RAW_UTF8_CAP];
    char cm_buf[VF_IOS_POLISHED_UTF8_CAP];

    size_t pt_len = vf_ios_utf8_safe_copy(pt_buf, sizeof(pt_buf), input->partial_utf8, input->partial_len);
    size_t rw_len = vf_ios_utf8_safe_copy(rw_buf, sizeof(rw_buf), input->raw_transcript_utf8, input->raw_transcript_len);
    size_t cm_len = vf_ios_utf8_safe_copy(cm_buf, sizeof(cm_buf), input->polished_commit_utf8, input->polished_commit_len);

    uint64_t prev_partial_gen = __atomic_load_n(&slot->partial_gen, __ATOMIC_RELAXED);
    uint64_t prev_commit_gen = __atomic_load_n(&slot->commit_gen, __ATOMIC_RELAXED);

    uint64_t next_partial_gen = input->is_new_partial ? (prev_partial_gen + 1ull) : prev_partial_gen;
    uint64_t next_commit_gen = input->is_new_commit ? (prev_commit_gen + 1ull) : prev_commit_gen;

    VfIosTranscriptSlot meta;
    memset(&meta, 0, 128u);
    meta.session_id = input->session_id;
    meta.commit_gen = next_commit_gen;
    meta.partial_gen = next_partial_gen;
    meta.state_tag = input->state_tag;
    meta.trigger_mode = input->trigger_mode;
    meta.signal_tag = input->signal_tag;
    meta.context_badge_tag = input->context_badge_tag;
    meta.partial_len = (uint32_t)pt_len;
    meta.raw_transcript_len = (uint32_t)rw_len;
    meta.polished_commit_len = (uint32_t)cm_len;
    meta.undo_stage = input->undo_stage;
    meta.replace_selection = input->replace_selection ? 1u : 0u;
    meta.secure_lock = input->secure_lock ? 1u : 0u;
    meta.notice_code = input->notice_code;
    if (input->badge_label != NULL) {
        vf_ios_utf8_safe_copy(meta.badge_label, VF_IOS_LABEL_CAP, input->badge_label, strlen(input->badge_label));
    }
    if (input->elapsed_label != NULL) {
        vf_ios_utf8_safe_copy(meta.elapsed_label, VF_IOS_LABEL_CAP, input->elapsed_label, strlen(input->elapsed_label));
    }
    meta.payload_crc32 = vf_compute_transcript_crc(&meta, pt_buf, rw_buf, cm_buf);

    uint32_t seq = __atomic_fetch_add(&hdr->app_text_seq, 1u, __ATOMIC_ACQ_REL);

    vf_shm_store_bytes_relaxed(slot, &meta, 128u);
    vf_shm_store_bytes_relaxed(slot->partial_utf8, pt_buf, pt_len + 1u);
    vf_shm_store_bytes_relaxed(slot->raw_transcript_utf8, rw_buf, rw_len + 1u);
    vf_shm_store_bytes_relaxed(slot->polished_commit_utf8, cm_buf, cm_len + 1u);

    __atomic_store_n(&hdr->state_tag, input->state_tag, __ATOMIC_RELAXED);
    __atomic_store_n(&hdr->active_session_id, input->session_id, __ATOMIC_RELAXED);
    if (input->is_new_commit) {
        uint64_t commits = __atomic_load_n(&region->layout->telemetry.total_commits, __ATOMIC_RELAXED);
        __atomic_store_n(&region->layout->telemetry.total_commits, commits + 1ull, __ATOMIC_RELAXED);
    }

    __atomic_store_n(&hdr->app_text_seq, seq + 2u, __ATOMIC_RELEASE);

    if (out_partial_gen != NULL) {
        *out_partial_gen = next_partial_gen;
    }
    if (out_commit_gen != NULL) {
        *out_commit_gen = next_commit_gen;
    }
    return VF_IOS_SHM_OK;
}

int32_t vf_ios_shm_read_transcript(
    const VfIosShmRegion *region,
    VfIosTranscriptSlot *out_slot,
    uint32_t max_retries
) {
    if (region == NULL || region->layout == NULL || out_slot == NULL) {
        return VF_IOS_SHM_ERR_INVALID;
    }
    const VfIosShmHeader *hdr = &region->layout->header;
    const VfIosTranscriptSlot *slot = &region->layout->text_slots.transcript;
    uint32_t limit = max_retries == 0u ? 1024u : max_retries;

    for (uint32_t attempt = 0; attempt < limit; ++attempt) {
        uint32_t s1 = __atomic_load_n(&hdr->app_text_seq, __ATOMIC_ACQUIRE);
        if ((s1 & 1u) != 0u) {
            if ((attempt & 63u) == 63u) {
                sched_yield();
            } else {
                vf_cpu_relax();
            }
            continue;
        }
        if (s1 == 0u) {
            memset(out_slot, 0, sizeof(*out_slot));
            return VF_IOS_SHM_OK;
        }

        vf_shm_load_bytes_relaxed(out_slot, slot, 128u);
        size_t pt_len = out_slot->partial_len < VF_IOS_PARTIAL_UTF8_CAP
            ? out_slot->partial_len
            : (VF_IOS_PARTIAL_UTF8_CAP - 1u);
        size_t rw_len = out_slot->raw_transcript_len < VF_IOS_RAW_UTF8_CAP
            ? out_slot->raw_transcript_len
            : (VF_IOS_RAW_UTF8_CAP - 1u);
        size_t cm_len = out_slot->polished_commit_len < VF_IOS_POLISHED_UTF8_CAP
            ? out_slot->polished_commit_len
            : (VF_IOS_POLISHED_UTF8_CAP - 1u);

        vf_shm_load_bytes_relaxed(out_slot->partial_utf8, slot->partial_utf8, pt_len + 1u);
        vf_shm_load_bytes_relaxed(out_slot->raw_transcript_utf8, slot->raw_transcript_utf8, rw_len + 1u);
        vf_shm_load_bytes_relaxed(out_slot->polished_commit_utf8, slot->polished_commit_utf8, cm_len + 1u);

        out_slot->partial_utf8[pt_len] = '\0';
        out_slot->raw_transcript_utf8[rw_len] = '\0';
        out_slot->polished_commit_utf8[cm_len] = '\0';
        out_slot->badge_label[VF_IOS_LABEL_CAP - 1u] = '\0';
        out_slot->elapsed_label[VF_IOS_LABEL_CAP - 1u] = '\0';

        VF_SHM_READ_FENCE();
        uint32_t s2 = __atomic_load_n(&hdr->app_text_seq, __ATOMIC_ACQUIRE);
        if (s1 == s2) {
            uint32_t expected_crc = vf_compute_transcript_crc(
                out_slot,
                out_slot->partial_utf8,
                out_slot->raw_transcript_utf8,
                out_slot->polished_commit_utf8
            );
            if (expected_crc != out_slot->payload_crc32) {
                return VF_IOS_SHM_ERR_CORRUPT;
            }
            return VF_IOS_SHM_OK;
        }
        vf_cpu_relax();
    }
    return VF_IOS_SHM_BUSY;
}

int32_t vf_ios_shm_push_preroll_pcm(
    VfIosShmRegion *region,
    const float *samples,
    size_t sample_count,
    uint32_t route_kind,
    uint64_t now_ns
) {
    if (region == NULL || region->layout == NULL || (sample_count > 0u && samples == NULL)) {
        return -1;
    }
    VfIosPcmPreRollRegion *ring = &region->layout->pcm_preroll;
    uint64_t cursor = __atomic_load_n(&ring->write_cursor, __ATOMIC_RELAXED);
    const size_t cap = VF_IOS_PCM_RING_CAPACITY_SAMPLES;

    size_t offset = 0u;
    if (sample_count > cap) {
        offset = sample_count - cap;
    }
    for (size_t i = offset; i < sample_count; ++i) {
        size_t idx = (size_t)((cursor + (uint64_t)(i - offset)) % (uint64_t)cap);
        uint32_t bits = 0u;
        memcpy(&bits, &samples[i], sizeof(bits));
        __atomic_store_n((uint32_t *)(void *)&ring->pcm_samples[idx], bits, __ATOMIC_RELAXED);
    }

    __atomic_store_n(&ring->route_kind, route_kind, __ATOMIC_RELAXED);
    __atomic_store_n(&ring->last_capture_ns, now_ns, __ATOMIC_RELAXED);
    __atomic_store_n(&ring->write_cursor, cursor + (uint64_t)(sample_count - offset), __ATOMIC_RELEASE);
    return 0;
}

size_t vf_ios_shm_read_preroll_pcm(
    const VfIosShmRegion *region,
    float *out_samples,
    size_t max_samples
) {
    if (region == NULL || region->layout == NULL || out_samples == NULL || max_samples == 0u) {
        return 0u;
    }
    const VfIosPcmPreRollRegion *ring = &region->layout->pcm_preroll;
    uint64_t cursor = __atomic_load_n(&ring->write_cursor, __ATOMIC_ACQUIRE);
    const size_t cap = VF_IOS_PCM_RING_CAPACITY_SAMPLES;
    size_t available = cursor < (uint64_t)cap ? (size_t)cursor : cap;
    size_t count = max_samples < available ? max_samples : available;
    uint64_t start = cursor - (uint64_t)count;

    for (size_t i = 0; i < count; ++i) {
        size_t idx = (size_t)((start + (uint64_t)i) % (uint64_t)cap);
        uint32_t bits = __atomic_load_n((const uint32_t *)(const void *)&ring->pcm_samples[idx], __ATOMIC_RELAXED);
        memcpy(&out_samples[i], &bits, sizeof(bits));
    }
    return count;
}

int32_t vf_ios_shm_push_lexicon_edit(
    VfIosShmRegion *region,
    bool is_secure_field,
    const char *original_utf8,
    size_t original_len,
    const char *corrected_utf8,
    size_t corrected_len
) {
    if (region == NULL || region->layout == NULL) {
        return -1;
    }
    /* Password/secure text inputs bypass lexicon learning completely (break-ui #11). */
    if (is_secure_field || original_utf8 == NULL || corrected_utf8 == NULL || original_len == 0u || corrected_len == 0u) {
        return 0;
    }
    VfIosTelemetrySlabRegion *tel = &region->layout->telemetry;
    uint64_t w = __atomic_load_n(&tel->lexicon_write_idx, __ATOMIC_RELAXED);
    uint64_t r = __atomic_load_n(&tel->lexicon_read_idx, __ATOMIC_ACQUIRE);
    if ((w - r) >= VF_IOS_LEXICON_RING_SLOTS) {
        return -2;
    }

    VfIosLexiconEntrySlot local;
    memset(&local, 0, sizeof(local));
    local.seq = w + 1ull;
    local.original_len = (uint32_t)vf_ios_utf8_safe_copy(
        local.original_utf8,
        sizeof(local.original_utf8),
        original_utf8,
        original_len
    );
    local.corrected_len = (uint32_t)vf_ios_utf8_safe_copy(
        local.corrected_utf8,
        sizeof(local.corrected_utf8),
        corrected_utf8,
        corrected_len
    );

    size_t slot_idx = (size_t)(w % VF_IOS_LEXICON_RING_SLOTS);
    vf_shm_store_bytes_relaxed(&tel->lexicon_ring[slot_idx], &local, sizeof(local));
    __atomic_store_n(&tel->lexicon_write_idx, w + 1ull, __ATOMIC_RELEASE);
    return 1;
}

int32_t vf_ios_shm_pop_lexicon_edit(
    VfIosShmRegion *region,
    VfIosLexiconEntrySlot *out_entry
) {
    if (region == NULL || region->layout == NULL || out_entry == NULL) {
        return -1;
    }
    VfIosTelemetrySlabRegion *tel = &region->layout->telemetry;
    uint64_t r = __atomic_load_n(&tel->lexicon_read_idx, __ATOMIC_RELAXED);
    uint64_t w = __atomic_load_n(&tel->lexicon_write_idx, __ATOMIC_ACQUIRE);
    if (r >= w) {
        return 0;
    }

    size_t slot_idx = (size_t)(r % VF_IOS_LEXICON_RING_SLOTS);
    vf_shm_load_bytes_relaxed(out_entry, &tel->lexicon_ring[slot_idx], sizeof(*out_entry));
    out_entry->original_utf8[VF_IOS_LEXICON_TERM_CAP - 1u] = '\0';
    out_entry->corrected_utf8[VF_IOS_LEXICON_TERM_CAP - 1u] = '\0';
    __atomic_store_n(&tel->lexicon_read_idx, r + 1ull, __ATOMIC_RELEASE);
    return 1;
}

void vf_ios_shm_record_extension_dirty_bytes(VfIosShmRegion *region, uint64_t dirty_bytes) {
    if (region == NULL || region->layout == NULL) {
        return;
    }
    __atomic_store_n(&region->layout->telemetry.extension_dirty_bytes, dirty_bytes, __ATOMIC_RELEASE);
}

uint64_t vf_ios_shm_read_extension_dirty_bytes(const VfIosShmRegion *region) {
    if (region == NULL || region->layout == NULL) {
        return 0u;
    }
    return __atomic_load_n(&region->layout->telemetry.extension_dirty_bytes, __ATOMIC_ACQUIRE);
}

uint64_t vf_ios_current_phys_footprint_bytes(void) {
#if defined(__APPLE__)
    task_vm_info_data_t info;
    memset(&info, 0, sizeof(info));
    mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
    kern_return_t kr = task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &count);
    if (kr == KERN_SUCCESS) {
        return (uint64_t)info.phys_footprint;
    }
#endif
    return 0u;
}
