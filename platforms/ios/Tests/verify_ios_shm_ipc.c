#define _POSIX_C_SOURCE 200809L

#include "../../../include/voxflow.h"
#include "../Sources/VoxFlowSharedIPC/include/voxflow_ios_shm.h"

#include <assert.h>
#include <inttypes.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define STRESS_UPDATES_PER_TRIAL 50000u
#define BENCH_TRIALS 5u
#define CORPUS_COUNT 5u

static const char *const kMultilingualCorpus[CORPUS_COUNT] = {
    "请把 ncnn::VulkanDevice 的 use_fp16_storage 设为 true，然后运行 cargo test --release。",
    "Đặng Thị Hồng Nhung 说：请检查 🚀👨‍👩‍👧‍👦 Rust FFI 的 UTF-16 surrogate pairs!",
    "افتح ملف Cargo.toml الآن وتحقق من CoreML ANE و Dynamic Island",
    "kubernetes_cluster_autoscaler_max_node_provision_time_seconds=42 bartholomew.fitzgerald@northwind-holdings.example.com",
    "Send it tomorrow at 4:00 PM. 顺便提醒团队检查 A16 iPhone15,2 FP16/LUT6 守护。"
};

static const char *const kRawCorpus[CORPUS_COUNT] = {
    "嗯 请把 ncnn VulkanDevice 的 use fp16 storage 设为 true 然后运行 cargo test release",
    "Đặng Thị Hồng Nhung 说 那个 请检查 🚀👨‍👩‍👧‍👦 Rust FFI 的 UTF-16 surrogate pairs",
    "افتح ملف Cargo.toml الآن اه وتحقق من CoreML ANE و Dynamic Island",
    "kubernetes cluster autoscaler max node provision time seconds equals 42 bartholomew fitzgerald",
    "send it tomorrow at 3 wait no 4pm 顺便提醒团队检查 A16 iPhone15,2"
};

static bool is_valid_utf8(const char *s, size_t len) {
    const uint8_t *b = (const uint8_t *)s;
    size_t i = 0u;
    while (i < len) {
        uint8_t c = b[i];
        if (c < 0x80u) {
            i += 1u;
        } else if ((c & 0xE0u) == 0xC0u) {
            if (i + 1u >= len || c < 0xC2u || (b[i + 1u] & 0xC0u) != 0x80u) {
                return false;
            }
            i += 2u;
        } else if ((c & 0xF0u) == 0xE0u) {
            if (i + 2u >= len || (b[i + 1u] & 0xC0u) != 0x80u || (b[i + 2u] & 0xC0u) != 0x80u) {
                return false;
            }
            if (c == 0xE0u && b[i + 1u] < 0xA0u) {
                return false;
            }
            if (c == 0xEDu && b[i + 1u] >= 0xA0u) {
                return false;
            }
            i += 3u;
        } else if ((c & 0xF8u) == 0xF0u) {
            if (i + 3u >= len || c > 0xF4u ||
                (b[i + 1u] & 0xC0u) != 0x80u ||
                (b[i + 2u] & 0xC0u) != 0x80u ||
                (b[i + 3u] & 0xC0u) != 0x80u) {
                return false;
            }
            if (c == 0xF0u && b[i + 1u] < 0x90u) {
                return false;
            }
            if (c == 0xF4u && b[i + 1u] >= 0x90u) {
                return false;
            }
            i += 4u;
        } else {
            return false;
        }
    }
    return s[len] == '\0';
}

static uint64_t read_process_rss_anon_kb(void) {
    FILE *fp = fopen("/proc/self/status", "r");
    if (fp == NULL) {
        return 0u;
    }
    char line[256];
    uint64_t rss_anon_kb = 0u;
    uint64_t vm_rss_kb = 0u;
    while (fgets(line, sizeof(line), fp) != NULL) {
        unsigned long long val = 0ull;
        if (sscanf(line, "RssAnon: %llu kB", &val) == 1) {
            rss_anon_kb = (uint64_t)val;
        } else if (sscanf(line, "VmRSS: %llu kB", &val) == 1) {
            vm_rss_kb = (uint64_t)val;
        }
    }
    fclose(fp);
    return rss_anon_kb > 0u ? rss_anon_kb : vm_rss_kb;
}

typedef struct StressSharedCtx {
    VfIosShmRegion app_region;
    VfIosShmRegion kb_region;
    VfIosShmRegion widget_region;
    uint32_t writer_done;
    uint64_t notify_cmd_count;
    uint64_t notify_partial_count;
    uint64_t notify_commit_count;
    uint64_t kb_wave_reads;
    uint64_t kb_text_reads;
    uint64_t kb_ctx_writes;
    uint64_t app_ctx_reads;
    uint64_t widget_wave_reads;
    uint64_t busy_skips;
    uint64_t torn_errors;
    uint64_t utf8_mismatch_errors;
} StressSharedCtx;

static void notify_counter_hook(void *user_data, const char *channel_name) {
    StressSharedCtx *ctx = (StressSharedCtx *)user_data;
    if (strcmp(channel_name, VF_IOS_DARWIN_NOTIFY_CMD) == 0) {
        __atomic_fetch_add(&ctx->notify_cmd_count, 1ull, __ATOMIC_RELAXED);
    } else if (strcmp(channel_name, VF_IOS_DARWIN_NOTIFY_PARTIAL) == 0) {
        __atomic_fetch_add(&ctx->notify_partial_count, 1ull, __ATOMIC_RELAXED);
    } else if (strcmp(channel_name, VF_IOS_DARWIN_NOTIFY_COMMIT) == 0) {
        __atomic_fetch_add(&ctx->notify_commit_count, 1ull, __ATOMIC_RELAXED);
    }
}

static void format_tagged_utf8(char *buf, size_t cap, uint64_t iter, const char *template_str) {
    snprintf(buf, cap, "[#%" PRIu64 "|%zu] %s", iter, (size_t)(iter % CORPUS_COUNT), template_str);
}

static bool verify_tagged_utf8(const char *actual, size_t actual_len, const char *const *table, uint64_t *out_iter) {
    if (!is_valid_utf8(actual, actual_len)) {
        return false;
    }
    unsigned long long parsed_iter = 0ull;
    unsigned long long parsed_idx = 0ull;
    if (sscanf(actual, "[#%llu|%llu] ", &parsed_iter, &parsed_idx) != 2) {
        return false;
    }
    if (parsed_idx >= CORPUS_COUNT || (parsed_iter % CORPUS_COUNT) != parsed_idx) {
        return false;
    }
    char expected[2048];
    format_tagged_utf8(expected, sizeof(expected), (uint64_t)parsed_iter, table[parsed_idx]);
    if (strlen(expected) != actual_len || memcmp(expected, actual, actual_len) != 0) {
        return false;
    }
    if (out_iter != NULL) {
        *out_iter = (uint64_t)parsed_iter;
    }
    return true;
}

static void *app_engine_thread_fn(void *arg) {
    StressSharedCtx *ctx = (StressSharedCtx *)arg;
    VfIosFieldContextSlot ctx_slot;
    char partial_buf[2048];
    char raw_buf[2048];
    char commit_buf[2048];

    for (uint64_t i = 1u; i <= STRESS_UPDATES_PER_TRIAL; ++i) {
        size_t cidx = (size_t)(i % CORPUS_COUNT);
        float base = 0.08f + 0.80f * (float)(i % 97u) / 96.0f;

        VfIosWaveformFrame wf;
        memset(&wf, 0, sizeof(wf));
        wf.session_id = 1000ull + (i / 16u);
        wf.elapsed_ms = i * 8ull;
        wf.rms_dbfs = -50.0f + (44.0f * base);
        for (size_t b = 0u; b < VF_IOS_WAVEFORM_BARS; ++b) {
            float v = base + (0.01f * (float)b);
            wf.bars[b] = v > 1.0f ? 1.0f : v;
        }
        if (vf_ios_shm_write_waveform(&ctx->app_region, &wf) != VF_IOS_SHM_OK) {
            __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
        }

        format_tagged_utf8(partial_buf, sizeof(partial_buf), i, kMultilingualCorpus[cidx]);
        format_tagged_utf8(raw_buf, sizeof(raw_buf), i, kRawCorpus[cidx]);
        format_tagged_utf8(commit_buf, sizeof(commit_buf), i, kMultilingualCorpus[cidx]);

        bool is_commit = ((i & 7u) == 0u);
        VfIosTranscriptInput tin;
        memset(&tin, 0, sizeof(tin));
        tin.session_id = wf.session_id;
        tin.is_new_partial = true;
        tin.is_new_commit = is_commit;
        tin.state_tag = is_commit ? VF_STATE_COMMITTED_WATCH : VF_STATE_CAPTURING;
        tin.trigger_mode = (uint32_t)(i % 3u);
        tin.signal_tag = is_commit ? VF_SIGNAL_READY_JADE : VF_SIGNAL_REC_VERMILION;
        tin.context_badge_tag = (uint32_t)(i % 6u);
        tin.undo_stage = is_commit ? VF_IOS_UNDO_POLISHED_ACTIVE : VF_IOS_UNDO_NONE;
        tin.replace_selection = ((i & 15u) == 0u);
        tin.secure_lock = false;
        tin.notice_code = VF_IOS_NOTICE_NONE;
        tin.badge_label = "Code";
        tin.elapsed_label = "0:12";
        tin.partial_utf8 = partial_buf;
        tin.partial_len = strlen(partial_buf);
        tin.raw_transcript_utf8 = raw_buf;
        tin.raw_transcript_len = strlen(raw_buf);
        tin.polished_commit_utf8 = commit_buf;
        tin.polished_commit_len = strlen(commit_buf);

        if (vf_ios_shm_write_transcript(&ctx->app_region, &tin, NULL, NULL) != VF_IOS_SHM_OK) {
            __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
        }
        vf_ios_shm_post_notification(
            &ctx->app_region,
            is_commit ? VF_IOS_DARWIN_NOTIFY_COMMIT : VF_IOS_DARWIN_NOTIFY_PARTIAL
        );

        if ((i & 31u) == 0u) {
            vf_ios_shm_write_app_heartbeat(
                &ctx->app_region,
                tin.state_tag,
                VF_IOS_FLAG_APP_WARM | VF_IOS_FLAG_MIC_ACTIVE | VF_IOS_FLAG_ANE_READY,
                tin.session_id,
                vf_ios_monotonic_ns()
            );
        }

        if ((i & 3u) == 0u) {
            int32_t rc = vf_ios_shm_read_field_context(&ctx->app_region, &ctx_slot, 256u);
            if (rc < 0) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            } else if (rc == VF_IOS_SHM_BUSY) {
                __atomic_fetch_add(&ctx->busy_skips, 1ull, __ATOMIC_RELAXED);
            } else if (ctx_slot.cmd_gen > 0u) {
                uint64_t parsed_b = 0u;
                uint64_t parsed_s = 0u;
                if (!verify_tagged_utf8(ctx_slot.before_input_utf8, ctx_slot.before_len, kMultilingualCorpus, &parsed_b) ||
                    !verify_tagged_utf8(ctx_slot.selected_text_utf8, ctx_slot.selected_len, kRawCorpus, &parsed_s)) {
                    __atomic_fetch_add(&ctx->utf8_mismatch_errors, 1ull, __ATOMIC_RELAXED);
                } else if (parsed_b != parsed_s) {
                    __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
                }
                __atomic_fetch_add(&ctx->app_ctx_reads, 1ull, __ATOMIC_RELAXED);
            }
        }
    }

    __atomic_store_n(&ctx->writer_done, 1u, __ATOMIC_RELEASE);
    return NULL;
}

static void *keyboard_extension_thread_fn(void *arg) {
    StressSharedCtx *ctx = (StressSharedCtx *)arg;
    VfIosWaveformFrame wf;
    VfIosTranscriptSlot tslot;
    char before_buf[2048];
    char selected_buf[2048];
    uint64_t last_wave_seq = 0u;
    uint64_t last_partial_gen = 0u;
    uint64_t kb_iter = 1u;

    while (__atomic_load_n(&ctx->writer_done, __ATOMIC_ACQUIRE) == 0u || last_partial_gen < STRESS_UPDATES_PER_TRIAL) {
        int32_t wrc = vf_ios_shm_read_waveform(&ctx->kb_region, &wf, 256u);
        if (wrc < 0) {
            __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
        } else if (wrc == VF_IOS_SHM_BUSY) {
            __atomic_fetch_add(&ctx->busy_skips, 1ull, __ATOMIC_RELAXED);
        } else if (wf.frame_seq > 0u) {
            if (wf.frame_seq < last_wave_seq) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            }
            last_wave_seq = wf.frame_seq;
            float base = wf.bars[0];
            float expected_rms = -50.0f + (44.0f * base);
            if (fabsf(wf.rms_dbfs - expected_rms) > 1e-4f) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            }
            for (size_t b = 1u; b < VF_IOS_WAVEFORM_BARS; ++b) {
                float exp_b = base + (0.01f * (float)b);
                if (exp_b > 1.0f) {
                    exp_b = 1.0f;
                }
                if (fabsf(wf.bars[b] - exp_b) > 1e-4f) {
                    __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
                }
            }
            __atomic_fetch_add(&ctx->kb_wave_reads, 1ull, __ATOMIC_RELAXED);
        }

        int32_t trc = vf_ios_shm_read_transcript(&ctx->kb_region, &tslot, 256u);
        if (trc < 0) {
            __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
        } else if (trc == VF_IOS_SHM_BUSY) {
            __atomic_fetch_add(&ctx->busy_skips, 1ull, __ATOMIC_RELAXED);
        } else if (tslot.partial_gen > 0u) {
            if (tslot.partial_gen < last_partial_gen) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            }
            last_partial_gen = tslot.partial_gen;
            uint64_t iter_p = 0u;
            uint64_t iter_r = 0u;
            uint64_t iter_c = 0u;
            bool ok_p = verify_tagged_utf8(tslot.partial_utf8, tslot.partial_len, kMultilingualCorpus, &iter_p);
            bool ok_r = verify_tagged_utf8(tslot.raw_transcript_utf8, tslot.raw_transcript_len, kRawCorpus, &iter_r);
            bool ok_c = verify_tagged_utf8(tslot.polished_commit_utf8, tslot.polished_commit_len, kMultilingualCorpus, &iter_c);
            if (!ok_p || !ok_r || !ok_c) {
                __atomic_fetch_add(&ctx->utf8_mismatch_errors, 1ull, __ATOMIC_RELAXED);
            } else if (iter_p != iter_r || iter_p != iter_c) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            }
            __atomic_fetch_add(&ctx->kb_text_reads, 1ull, __ATOMIC_RELAXED);
        }

        if (__atomic_load_n(&ctx->writer_done, __ATOMIC_RELAXED) == 0u && kb_iter <= 25000u) {
            size_t cidx = (size_t)(kb_iter % CORPUS_COUNT);
            format_tagged_utf8(before_buf, sizeof(before_buf), kb_iter, kMultilingualCorpus[cidx]);
            format_tagged_utf8(selected_buf, sizeof(selected_buf), kb_iter, kRawCorpus[cidx]);

            VfIosFieldContextInput fin;
            memset(&fin, 0, sizeof(fin));
            fin.timestamp_ms = kb_iter * 5ull;
            fin.cmd_tag = (kb_iter & 1u) ? VF_IOS_CMD_TRIGGER_DOWN : VF_IOS_CMD_TRIGGER_UP;
            fin.keyboard_type = VF_IOS_KBTYPE_ASCII_CODE;
            fin.profile_tag = VF_CONTEXT_CODE_IDE;
            fin.chinese_script_tag = VF_CHINESE_SCRIPT_AUTO;
            fin.is_secure_text_entry = false;
            fin.supports_marked_text = true;
            fin.has_full_access = true;
            fin.host_bundle_utf8 = "com.tencent.xin";
            fin.host_bundle_len = strlen("com.tencent.xin");
            fin.before_input_utf8 = before_buf;
            fin.before_input_len = strlen(before_buf);
            fin.after_input_utf8 = " }";
            fin.after_input_len = 2u;
            fin.selected_text_utf8 = selected_buf;
            fin.selected_text_len = strlen(selected_buf);

            if (vf_ios_shm_write_field_context(&ctx->kb_region, &fin, NULL) != VF_IOS_SHM_OK) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            }
            vf_ios_shm_post_notification(&ctx->kb_region, VF_IOS_DARWIN_NOTIFY_CMD);
            __atomic_fetch_add(&ctx->kb_ctx_writes, 1ull, __ATOMIC_RELAXED);
            ++kb_iter;
        } else if (__atomic_load_n(&ctx->writer_done, __ATOMIC_ACQUIRE) != 0u &&
                   last_partial_gen >= STRESS_UPDATES_PER_TRIAL) {
            break;
        }
    }
    return NULL;
}

static void *dynamic_island_widget_thread_fn(void *arg) {
    StressSharedCtx *ctx = (StressSharedCtx *)arg;
    VfIosWaveformFrame wf;
    uint64_t prev_seq = 0u;

    while (__atomic_load_n(&ctx->writer_done, __ATOMIC_ACQUIRE) == 0u) {
        int32_t wrc = vf_ios_shm_read_waveform(&ctx->widget_region, &wf, 256u);
        if (wrc < 0) {
            __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
        } else if (wrc == VF_IOS_SHM_BUSY) {
            __atomic_fetch_add(&ctx->busy_skips, 1ull, __ATOMIC_RELAXED);
        } else if (wf.frame_seq > 0u) {
            if (wf.frame_seq < prev_seq) {
                __atomic_fetch_add(&ctx->torn_errors, 1ull, __ATOMIC_RELAXED);
            }
            prev_seq = wf.frame_seq;
            __atomic_fetch_add(&ctx->widget_wave_reads, 1ull, __ATOMIC_RELAXED);
        }
    }
    return NULL;
}

static void test_utf8_boundary_and_preroll_and_secure_shield(VfIosShmRegion *app, VfIosShmRegion *kb) {
    const char *emoji_cjk = "你好🚀世界Đặng";
    for (size_t cap = 1u; cap <= strlen(emoji_cjk) + 2u; ++cap) {
        char dst[64];
        memset(dst, 0x7F, sizeof(dst));
        size_t copied = vf_ios_utf8_safe_copy(dst, cap, emoji_cjk, strlen(emoji_cjk));
        assert(copied < cap);
        assert(is_valid_utf8(dst, copied));
        assert(memcmp(dst, emoji_cjk, copied) == 0);
    }

    float pcm_in[60000];
    for (size_t i = 0u; i < 60000u; ++i) {
        pcm_in[i] = sinf((float)i * 0.01f);
    }
    assert(vf_ios_shm_push_preroll_pcm(app, pcm_in, 60000u, 1u, vf_ios_monotonic_ns()) == 0);

    float preroll_out[VF_IOS_PCM_PREROLL_SAMPLES_300MS];
    size_t got = vf_ios_shm_read_preroll_pcm(kb, preroll_out, VF_IOS_PCM_PREROLL_SAMPLES_300MS);
    assert(got == VF_IOS_PCM_PREROLL_SAMPLES_300MS);
    for (size_t i = 0u; i < VF_IOS_PCM_PREROLL_SAMPLES_300MS; ++i) {
        float expected = pcm_in[60000u - VF_IOS_PCM_PREROLL_SAMPLES_300MS + i];
        assert(fabsf(preroll_out[i] - expected) == 0.0f);
    }

    assert(vf_ios_shm_push_lexicon_edit(kb, true, "Vox Flow", 8u, "VoxFlow", 7u) == 0);
    VfIosLexiconEntrySlot lex_out;
    assert(vf_ios_shm_pop_lexicon_edit(app, &lex_out) == 0);

    assert(vf_ios_shm_push_lexicon_edit(kb, false, "西加加", strlen("西加加"), "C++", 3u) == 1);
    assert(vf_ios_shm_pop_lexicon_edit(app, &lex_out) == 1);
    assert(strcmp(lex_out.original_utf8, "西加加") == 0);
    assert(strcmp(lex_out.corrected_utf8, "C++") == 0);

    vf_ios_shm_record_extension_dirty_bytes(kb, 16ull * 1024ull * 1024ull);
    uint64_t reported_dirty = vf_ios_shm_read_extension_dirty_bytes(app);
    assert(reported_dirty == 16ull * 1024ull * 1024ull);
    assert(reported_dirty < 24ull * 1024ull * 1024ull);
}

#if defined(VOXFLOW_LINK_FFI)
typedef struct MockAneIpcBridge {
    VfIosShmRegion *app_shm;
    VfIosShmRegion *kb_shm;
    char marked_text[1024];
    char document_text[2048];
    uint32_t marked_updates;
    uint32_t commits;
} MockAneIpcBridge;

static int32_t mock_ane_vad_prob(
    void *user_data,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    float *out_speech_prob
) {
    (void)user_data;
    (void)pcm_f32;
    (void)sample_count;
    (void)sample_rate_hz;
    *out_speech_prob = 0.94f;
    return VF_OK;
}

static int32_t mock_ane_stream_push(
    void *user_data,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    char *out_partial_utf8,
    size_t out_cap,
    size_t *out_written
) {
    (void)user_data;
    (void)pcm_f32;
    (void)sample_count;
    (void)sample_rate_hz;
    const char *p = "send it tomorrow at 3 wait no 4pm";
    *out_written = vf_ios_utf8_safe_copy(out_partial_utf8, out_cap, p, strlen(p));
    return VF_OK;
}

static int32_t mock_ane_stream_reset(void *user_data) {
    (void)user_data;
    return VF_OK;
}

static int32_t mock_ane_final_transcribe(
    void *user_data,
    char *out_final_utf8,
    size_t out_cap,
    size_t *out_written
) {
    (void)user_data;
    const char *raw = "uh send it tomorrow at 3, wait no, 4pm";
    *out_written = vf_ios_utf8_safe_copy(out_final_utf8, out_cap, raw, strlen(raw));
    return VF_OK;
}

static int32_t mock_ane_neural_polish(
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
) {
    (void)user_data;
    (void)raw_utf8;
    (void)raw_len;
    (void)profile_tag;
    (void)selected_utf8;
    (void)selected_len;
    (void)is_secure_field;
    const char *polished = "Send it tomorrow at 4:00 PM.";
    *out_written = vf_ios_utf8_safe_copy(out_polished_utf8, out_cap, polished, strlen(polished));
    return VF_OK;
}

static int32_t mock_client_set_preedit(void *user_data, const char *utf8_ptr, size_t utf8_len) {
    MockAneIpcBridge *b = (MockAneIpcBridge *)user_data;
    VfIosTranscriptInput tin;
    memset(&tin, 0, sizeof(tin));
    tin.session_id = 1u;
    tin.is_new_partial = true;
    tin.state_tag = VF_STATE_CAPTURING;
    tin.partial_utf8 = utf8_ptr;
    tin.partial_len = utf8_len;
    assert(vf_ios_shm_write_transcript(b->app_shm, &tin, NULL, NULL) == 0);

    VfIosTranscriptSlot rx;
    assert(vf_ios_shm_read_transcript(b->kb_shm, &rx, 1024u) == 0);
    vf_ios_utf8_safe_copy(b->marked_text, sizeof(b->marked_text), rx.partial_utf8, rx.partial_len);
    b->marked_updates += 1u;
    return VF_OK;
}

static int32_t mock_client_clear_preedit(void *user_data) {
    MockAneIpcBridge *b = (MockAneIpcBridge *)user_data;
    b->marked_text[0] = '\0';
    return VF_OK;
}

static int32_t mock_client_commit_text(
    void *user_data,
    const char *utf8_ptr,
    size_t utf8_len,
    bool replace_selection
) {
    MockAneIpcBridge *b = (MockAneIpcBridge *)user_data;
    VfIosTranscriptInput tin;
    memset(&tin, 0, sizeof(tin));
    tin.session_id = 1u;
    tin.is_new_commit = true;
    tin.state_tag = VF_STATE_COMMITTED_WATCH;
    tin.undo_stage = VF_IOS_UNDO_POLISHED_ACTIVE;
    tin.replace_selection = replace_selection;
    tin.polished_commit_utf8 = utf8_ptr;
    tin.polished_commit_len = utf8_len;
    assert(vf_ios_shm_write_transcript(b->app_shm, &tin, NULL, NULL) == 0);

    VfIosTranscriptSlot rx;
    assert(vf_ios_shm_read_transcript(b->kb_shm, &rx, 1024u) == 0);
    b->marked_text[0] = '\0';
    vf_ios_utf8_safe_copy(b->document_text, sizeof(b->document_text), rx.polished_commit_utf8, rx.polished_commit_len);
    b->commits += 1u;
    return VF_OK;
}

static int32_t mock_client_replace_last_commit(
    void *user_data,
    const char *old_utf8_ptr,
    size_t old_utf8_len,
    const char *new_utf8_ptr,
    size_t new_utf8_len
) {
    MockAneIpcBridge *b = (MockAneIpcBridge *)user_data;
    assert(strlen(b->document_text) == old_utf8_len);
    assert(memcmp(b->document_text, old_utf8_ptr, old_utf8_len) == 0);
    vf_ios_utf8_safe_copy(b->document_text, sizeof(b->document_text), new_utf8_ptr, new_utf8_len);
    return VF_OK;
}

static void mock_client_hud_update(void *user_data, const VfHudSnapshot *snapshot) {
    MockAneIpcBridge *b = (MockAneIpcBridge *)user_data;
    assert(!snapshot->can_take_focus);
    VfIosWaveformFrame wf;
    memset(&wf, 0, sizeof(wf));
    wf.session_id = snapshot->session_id;
    wf.elapsed_ms = snapshot->elapsed_ms;
    wf.rms_dbfs = snapshot->rms_dbfs;
    memcpy(wf.bars, snapshot->bars, sizeof(wf.bars));
    assert(vf_ios_shm_write_waveform(b->app_shm, &wf) == 0);
}

static void test_rust_ffi_e2e_over_shm(VfIosShmRegion *app, VfIosShmRegion *kb) {
    assert(vf_ffi_abi_version() == VF_ABI_VERSION);

    MockAneIpcBridge bridge;
    memset(&bridge, 0, sizeof(bridge));
    bridge.app_shm = app;
    bridge.kb_shm = kb;

    VfNeuralBackendVTable vtable = {
        .user_data = &bridge,
        .vad_frame_samples = 512u,
        .vad_sample_rate_hz = 16000u,
        .vad_prob = mock_ane_vad_prob,
        .stream_push_pcm = mock_ane_stream_push,
        .stream_reset = mock_ane_stream_reset,
        .final_transcribe = mock_ane_final_transcribe,
        .neural_polish = mock_ane_neural_polish,
        .destroy = NULL
    };
    VfClientCallbacks callbacks = {
        .user_data = &bridge,
        .on_set_preedit = mock_client_set_preedit,
        .on_clear_preedit = mock_client_clear_preedit,
        .on_commit_text = mock_client_commit_text,
        .on_replace_last_commit = mock_client_replace_last_commit,
        .on_hud_update = mock_client_hud_update,
        .on_clipboard_fallback = NULL,
        .destroy = NULL
    };

    VfSessionHandle *session = NULL;
    assert(vf_session_create(&vtable, &callbacks, &session) == VF_OK);
    assert(session != NULL);

    const char *ios_hotwords_json =
        "[{\"canonical\":\"VoxFlow\",\"aliases\":[\"Vox Flow\"],\"phonetic_keys\":[],"
        "\"boost_score\":2.5,\"observation_count\":2,\"source\":\"ImplicitAutoLearned\"},"
        "{\"canonical\":\"C++\",\"aliases\":[\"西加加\"],\"boost_score\":2.5,\"observation_count\":1}]";
    assert(
        vf_session_set_hotwords_json(session, ios_hotwords_json, strlen(ios_hotwords_json)) == VF_OK
    );

    VfContextSnapshot ctx;
    memset(&ctx, 0, sizeof(ctx));
    ctx.profile_tag = VF_CONTEXT_EMAIL;
    ctx.chinese_script_tag = VF_CHINESE_SCRIPT_AUTO;
    ctx.app_name = "MobileMail";
    ctx.app_id = "com.apple.mobilemail";
    ctx.locale = "en_US";
    ctx.supports_inline_preedit = true;
    ctx.is_secure_field = false;

    assert(vf_session_trigger_down(session, 1000ull, &ctx) == VF_OK);
    assert(vf_session_state_tag(session) == VF_STATE_CAPTURING);

    float audio_frame[1024];
    for (size_t i = 0u; i < 1024u; ++i) {
        audio_frame[i] = 0.25f * sinf((float)i * 0.1f);
    }
    assert(vf_session_push_audio(session, audio_frame, 1024u, 16000u, 1120ull) == VF_OK);
    assert(bridge.marked_updates > 0u);

    assert(vf_session_trigger_up(session, 1350ull) == VF_OK);
    assert(vf_session_state_tag(session) == VF_STATE_COMMITTED_WATCH);
    assert(strcmp(bridge.document_text, "Send it tomorrow at 4:00 PM.") == 0);
    assert(bridge.marked_text[0] == '\0');

    assert(vf_session_undo(session, 2000ull) == VF_OK);
    assert(strcmp(bridge.document_text, "uh send it tomorrow at 3, wait no, 4pm") == 0);

    assert(vf_session_undo(session, 2500ull) == VF_OK);
    assert(bridge.document_text[0] == '\0');
    assert(vf_session_state_tag(session) == VF_STATE_IDLE);

    vf_session_destroy(session);
}
#endif

static int cmp_double(const void *a, const void *b) {
    double da = *(const double *)a;
    double db = *(const double *)b;
    return (da > db) - (da < db);
}

int main(void) {
    assert(sizeof(VfIosShmHeader) == 64u);
    assert(sizeof(VfIosWaveformRegion) == 4096u);
    assert(sizeof(VfIosTextSlotsRegion) == 65536u);
    assert(sizeof(VfIosPcmPreRollRegion) == 184320u);
    assert(sizeof(VfIosTelemetrySlabRegion) == 8128u);
    assert(sizeof(VfIosShmLayout) == 262144u);
    assert(vf_ios_crc32("123456789", 9u) == 0xCBF43926u);

    uint64_t rss_before_kb = read_process_rss_anon_kb();
    double trial_ms[BENCH_TRIALS];
    uint64_t total_wave_reads = 0u;
    uint64_t total_text_reads = 0u;
    uint64_t total_ctx_reads = 0u;
    uint64_t total_widget_reads = 0u;

    char shm_path[256];
    snprintf(shm_path, sizeof(shm_path), "/tmp/voxflow_ios_ipc_verify_%ld.shm", (long)getpid());
    unlink(shm_path);
    {
        VfIosShmRegion unit_app;
        VfIosShmRegion unit_kb;
        assert(vf_ios_shm_open(&unit_app, shm_path, true) == VF_IOS_SHM_OK);
        assert(vf_ios_shm_open(&unit_kb, shm_path, false) == VF_IOS_SHM_OK);
        test_utf8_boundary_and_preroll_and_secure_shield(&unit_app, &unit_kb);
#if defined(VOXFLOW_LINK_FFI)
        test_rust_ffi_e2e_over_shm(&unit_app, &unit_kb);
#endif
        vf_ios_shm_close(&unit_kb);
        vf_ios_shm_close(&unit_app);
        unlink(shm_path);
    }

    for (uint32_t trial = 0u; trial < BENCH_TRIALS; ++trial) {
        unlink(shm_path);

        StressSharedCtx ctx;
        memset(&ctx, 0, sizeof(ctx));

        assert(vf_ios_shm_open(&ctx.app_region, shm_path, true) == VF_IOS_SHM_OK);
        assert(vf_ios_shm_open(&ctx.kb_region, shm_path, false) == VF_IOS_SHM_OK);
        assert(vf_ios_shm_open(&ctx.widget_region, shm_path, false) == VF_IOS_SHM_OK);
        assert(ctx.app_region.layout != ctx.kb_region.layout);
        assert(ctx.app_region.mapped_bytes == VF_IOS_SHM_TOTAL_BYTES);

        struct stat st;
        assert(stat(shm_path, &st) == 0);
        assert((size_t)st.st_size == 262144u);

        vf_ios_shm_set_notify_hook(&ctx.app_region, notify_counter_hook, &ctx);
        vf_ios_shm_set_notify_hook(&ctx.kb_region, notify_counter_hook, &ctx);

        uint64_t t0_ns = vf_ios_monotonic_ns();

        pthread_t app_thread;
        pthread_t kb_thread;
        pthread_t widget_thread;
        assert(pthread_create(&kb_thread, NULL, keyboard_extension_thread_fn, &ctx) == 0);
        assert(pthread_create(&widget_thread, NULL, dynamic_island_widget_thread_fn, &ctx) == 0);
        assert(pthread_create(&app_thread, NULL, app_engine_thread_fn, &ctx) == 0);

        assert(pthread_join(app_thread, NULL) == 0);
        assert(pthread_join(kb_thread, NULL) == 0);
        assert(pthread_join(widget_thread, NULL) == 0);

        uint64_t t1_ns = vf_ios_monotonic_ns();
        trial_ms[trial] = (double)(t1_ns - t0_ns) / 1e6;

        assert(ctx.torn_errors == 0u);
        assert(ctx.utf8_mismatch_errors == 0u);
        assert(ctx.kb_wave_reads > 0u);
        assert(ctx.kb_text_reads > 0u);
        assert(ctx.notify_partial_count + ctx.notify_commit_count == STRESS_UPDATES_PER_TRIAL);
        assert(vf_ios_shm_is_app_warm(&ctx.kb_region, vf_ios_monotonic_ns(), 5000000000ull));

        VfIosTranscriptSlot final_slot;
        assert(vf_ios_shm_read_transcript(&ctx.kb_region, &final_slot, 1024u) == 0);
        uint64_t final_iter = 0u;
        assert(verify_tagged_utf8(final_slot.partial_utf8, final_slot.partial_len, kMultilingualCorpus, &final_iter));
        assert(final_iter == STRESS_UPDATES_PER_TRIAL);

        total_wave_reads += ctx.kb_wave_reads;
        total_text_reads += ctx.kb_text_reads;
        total_ctx_reads += ctx.app_ctx_reads;
        total_widget_reads += ctx.widget_wave_reads;

        vf_ios_shm_close(&ctx.widget_region);
        vf_ios_shm_close(&ctx.kb_region);
        vf_ios_shm_close(&ctx.app_region);
        unlink(shm_path);
    }

    uint64_t rss_after_kb = read_process_rss_anon_kb();
    assert(rss_after_kb < 24ull * 1024ull);

    qsort(trial_ms, BENCH_TRIALS, sizeof(double), cmp_double);
    double median_ms = trial_ms[BENCH_TRIALS / 2u];
    double min_ms = trial_ms[0];
    double max_ms = trial_ms[BENCH_TRIALS - 1u];
    double ns_per_update = (median_ms * 1e6) / (double)STRESS_UPDATES_PER_TRIAL;

    printf(
        "PASS verify_ios_shm_ipc: slab=%u B (256 KB), trials=%u, updates/trial=%u, "
        "torn_reads=0, utf8_errors=0, rss_before=%" PRIu64 " KB, rss_after=%" PRIu64 " KB (< 24576 KB budget), "
        "median=%.2f ms (range %.2f..%.2f ms, %.1f ns/update), "
        "reads(kb_wave=%" PRIu64 ", kb_text=%" PRIu64 ", app_ctx=%" PRIu64 ", island_wave=%" PRIu64 ")\n",
        VF_IOS_SHM_TOTAL_BYTES,
        BENCH_TRIALS,
        STRESS_UPDATES_PER_TRIAL,
        rss_before_kb,
        rss_after_kb,
        median_ms,
        min_ms,
        max_ms,
        ns_per_update,
        total_wave_reads,
        total_text_reads,
        total_ctx_reads,
        total_widget_reads
    );
    return 0;
}
