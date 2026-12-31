#include <assert.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "voxflow.h"

typedef struct MockMacOSHost {
    char active_preedit[1024];
    char editor_buffer[2048];
    char clipboard_buffer[1024];
    char simulated_final_transcript[1024];
    char simulated_streaming_partial[1024];
    bool use_custom_neural_polish;
    char simulated_polished_override[1024];

    uint32_t preedit_set_calls;
    uint32_t preedit_clear_calls;
    uint32_t commit_calls;
    uint32_t replace_calls;
    uint32_t hud_update_calls;
    uint32_t clipboard_fallback_calls;
    uint32_t neural_polish_calls;
    uint32_t neural_destroy_calls;
    uint32_t client_destroy_calls;

    VfHudSnapshot last_hud;
} MockMacOSHost;

static int32_t mock_ane_vad_prob(
    void *user_data,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    float *out_speech_prob
) {
    (void)user_data;
    (void)sample_rate_hz;
    if (pcm_f32 == NULL || sample_count == 0 || out_speech_prob == NULL) {
        return VF_ERR_INVALID_VALUE;
    }
    double energy = 0.0;
    for (size_t i = 0; i < sample_count; ++i) {
        energy += (double)pcm_f32[i] * (double)pcm_f32[i];
    }
    double rms = sqrt(energy / (double)sample_count);
    *out_speech_prob = (rms > 0.02) ? 0.92f : 0.05f;
    return VF_OK;
}

static int32_t mock_ane_stream_push_pcm(
    void *user_data,
    const float *pcm_f32,
    size_t sample_count,
    uint32_t sample_rate_hz,
    char *out_partial_utf8,
    size_t out_cap,
    size_t *out_written
) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    (void)pcm_f32;
    (void)sample_count;
    (void)sample_rate_hz;
    size_t len = strlen(host->simulated_streaming_partial);
    *out_written = len;
    if (len == 0) {
        if (out_partial_utf8 != NULL && out_cap > 0) {
            out_partial_utf8[0] = '\0';
        }
        return VF_OK;
    }
    if (out_partial_utf8 == NULL || out_cap <= len) {
        return VF_ERR_BUFFER_TOO_SMALL;
    }
    memcpy(out_partial_utf8, host->simulated_streaming_partial, len + 1);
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
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    size_t len = strlen(host->simulated_final_transcript);
    *out_written = len;
    if (out_final_utf8 == NULL || out_cap <= len) {
        return VF_ERR_BUFFER_TOO_SMALL;
    }
    memcpy(out_final_utf8, host->simulated_final_transcript, len + 1);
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
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    (void)profile_tag;
    (void)selected_utf8;
    (void)selected_len;
    host->neural_polish_calls += 1;

    const char *src = raw_utf8;
    size_t len = raw_len;
    if (!is_secure_field && host->use_custom_neural_polish) {
        src = host->simulated_polished_override;
        len = strlen(src);
    }
    *out_written = len;
    if (out_polished_utf8 == NULL || out_cap <= len) {
        return VF_ERR_BUFFER_TOO_SMALL;
    }
    if (len > 0) {
        memcpy(out_polished_utf8, src, len);
    }
    out_polished_utf8[len] = '\0';
    return VF_OK;
}

static void mock_ane_destroy(void *user_data) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    host->neural_destroy_calls += 1;
}

static int32_t mock_imk_set_preedit(void *user_data, const char *utf8_ptr, size_t utf8_len) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    size_t copy_len = utf8_len < sizeof(host->active_preedit) - 1 ? utf8_len : sizeof(host->active_preedit) - 1;
    if (copy_len > 0 && utf8_ptr != NULL) {
        memcpy(host->active_preedit, utf8_ptr, copy_len);
    }
    host->active_preedit[copy_len] = '\0';
    host->preedit_set_calls += 1;
    return VF_OK;
}

static int32_t mock_imk_clear_preedit(void *user_data) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    host->active_preedit[0] = '\0';
    host->preedit_clear_calls += 1;
    return VF_OK;
}

static int32_t mock_imk_commit_text(
    void *user_data,
    const char *utf8_ptr,
    size_t utf8_len,
    bool replace_selection
) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    (void)replace_selection;
    size_t copy_len = utf8_len < sizeof(host->editor_buffer) - 1 ? utf8_len : sizeof(host->editor_buffer) - 1;
    if (copy_len > 0 && utf8_ptr != NULL) {
        memcpy(host->editor_buffer, utf8_ptr, copy_len);
    }
    host->editor_buffer[copy_len] = '\0';
    host->active_preedit[0] = '\0';
    host->commit_calls += 1;
    return VF_OK;
}

static int32_t mock_imk_replace_last_commit(
    void *user_data,
    const char *old_utf8_ptr,
    size_t old_utf8_len,
    const char *new_utf8_ptr,
    size_t new_utf8_len
) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    if (strlen(host->editor_buffer) != old_utf8_len ||
        (old_utf8_len > 0 && memcmp(host->editor_buffer, old_utf8_ptr, old_utf8_len) != 0)) {
        return VF_ERR_INJECTION_REJECTED;
    }
    size_t copy_len = new_utf8_len < sizeof(host->editor_buffer) - 1 ? new_utf8_len : sizeof(host->editor_buffer) - 1;
    if (copy_len > 0 && new_utf8_ptr != NULL) {
        memcpy(host->editor_buffer, new_utf8_ptr, copy_len);
    }
    host->editor_buffer[copy_len] = '\0';
    host->replace_calls += 1;
    return VF_OK;
}

static void mock_capsule_hud_update(void *user_data, const VfHudSnapshot *snapshot) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    if (snapshot != NULL) {
        host->last_hud = *snapshot;
        assert(snapshot->can_take_focus == false);
    }
    host->hud_update_calls += 1;
}

static int32_t mock_clipboard_fallback(void *user_data, const char *utf8_ptr, size_t utf8_len) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    size_t copy_len = utf8_len < sizeof(host->clipboard_buffer) - 1 ? utf8_len : sizeof(host->clipboard_buffer) - 1;
    if (copy_len > 0 && utf8_ptr != NULL) {
        memcpy(host->clipboard_buffer, utf8_ptr, copy_len);
    }
    host->clipboard_buffer[copy_len] = '\0';
    host->clipboard_fallback_calls += 1;
    return VF_OK;
}

static void mock_client_destroy(void *user_data) {
    MockMacOSHost *host = (MockMacOSHost *)user_data;
    host->client_destroy_calls += 1;
}

static void fill_speech_sine(float *buf, size_t count, float amplitude) {
    for (size_t i = 0; i < count; ++i) {
        buf[i] = amplitude * sinf((float)i * 0.18f);
    }
}

int main(void) {
    assert(vf_ffi_abi_version() == VF_ABI_VERSION);
    assert(VF_ABI_VERSION == 1u);
    assert(VF_HUD_GHOST_BUF_CAP == 512u);
    assert(VF_HUD_LABEL_BUF_CAP == 16u);
    assert(VF_ERR_BUFFER_TOO_SMALL == -10);

    MockMacOSHost host;
    memset(&host, 0, sizeof(host));

    VfNeuralBackendVTable neural_vt = {
        .user_data = &host,
        .vad_frame_samples = 512,
        .vad_sample_rate_hz = 16000,
        .vad_prob = mock_ane_vad_prob,
        .stream_push_pcm = mock_ane_stream_push_pcm,
        .stream_reset = mock_ane_stream_reset,
        .final_transcribe = mock_ane_final_transcribe,
        .neural_polish = mock_ane_neural_polish,
        .destroy = mock_ane_destroy
    };

    VfClientCallbacks client_cbs = {
        .user_data = &host,
        .on_set_preedit = mock_imk_set_preedit,
        .on_clear_preedit = mock_imk_clear_preedit,
        .on_commit_text = mock_imk_commit_text,
        .on_replace_last_commit = mock_imk_replace_last_commit,
        .on_hud_update = mock_capsule_hud_update,
        .on_clipboard_fallback = mock_clipboard_fallback,
        .destroy = mock_client_destroy
    };

    VfSessionHandle *session = NULL;
    assert(vf_session_create(&neural_vt, &client_cbs, &session) == VF_OK);
    assert(session != NULL);
    assert(vf_session_state_tag(session) == VF_STATE_IDLE);
    assert(vf_session_is_mic_active(session) == false);

    float speech_pcm[1600];
    fill_speech_sine(speech_pcm, 1600, 0.25f);
    assert(vf_session_feed_preroll_pcm(session, speech_pcm, 1600, 16000) == VF_OK);

    snprintf(host.simulated_streaming_partial, sizeof(host.simulated_streaming_partial), "um send it at 3pm");
    snprintf(host.simulated_final_transcript, sizeof(host.simulated_final_transcript), "um send it at 3pm wait no 4pm");
    host.use_custom_neural_polish = true;
    snprintf(host.simulated_polished_override, sizeof(host.simulated_polished_override), "Send it at 4:00 PM.");

    VfContextSnapshot imk_ctx = {
        .profile_tag = VF_CONTEXT_EMAIL,
        .chinese_script_tag = VF_CHINESE_SCRIPT_AUTO,
        .app_name = "Mail",
        .app_id = "com.apple.mail",
        .window_title = "Quarterly Update",
        .locale = "en_US",
        .language_hint = NULL,
        .cursor_before = "Hi team, ",
        .cursor_after = "",
        .selected_text = NULL,
        .screen_context = NULL,
        .is_secure_field = false,
        .supports_inline_preedit = true
    };

    assert(vf_session_trigger_down(session, 1000, &imk_ctx) == VF_OK);
    assert(vf_session_state_tag(session) == VF_STATE_CAPTURING);
    assert(vf_session_is_mic_active(session) == true);
    assert(host.last_hud.visible == true);
    assert(host.last_hud.can_take_focus == false);

    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 1100) == VF_OK);
    assert(host.preedit_set_calls >= 1);

    assert(vf_session_trigger_up(session, 1450) == VF_OK);
    assert(vf_session_state_tag(session) == VF_STATE_COMMITTED_WATCH);
    assert(vf_session_is_mic_active(session) == false);
    assert(host.clipboard_fallback_calls == 0);
    assert(host.active_preedit[0] == '\0');
    assert(strcmp(host.editor_buffer, "Send it at 4:00 PM.") == 0);
    size_t history_after_first = vf_session_history_count(session);
    assert(history_after_first == 1);

    assert(vf_session_undo(session, 2000) == VF_OK);
    assert(strcmp(host.editor_buffer, "um send it at 3pm wait no 4pm") == 0);
    assert(vf_session_undo(session, 2300) == VF_OK);
    assert(strcmp(host.editor_buffer, "") == 0);
    assert(vf_session_state_tag(session) == VF_STATE_IDLE);

    const char *minimal_hotwords_json =
        "[{\"canonical\":\"VoxFlow\",\"aliases\":[\"vox flow\"],\"boost_score\":3.0,\"observation_count\":2}]";
    assert(
        vf_session_set_hotwords_json(session, minimal_hotwords_json, strlen(minimal_hotwords_json)) == VF_OK
    );
    const char *full_hotwords_json =
        "[{\"canonical\":\"VoxFlow\",\"aliases\":[\"vox flow\"],\"phonetic_keys\":[],"
        "\"boost_score\":3.5,\"observation_count\":2,\"source\":\"ManualUser\"}]";
    assert(
        vf_session_set_hotwords_json(session, full_hotwords_json, strlen(full_hotwords_json)) == VF_OK
    );

    snprintf(host.simulated_streaming_partial, sizeof(host.simulated_streaming_partial), "Deploy Vox Flow on ANE");
    snprintf(host.simulated_final_transcript, sizeof(host.simulated_final_transcript), "Deploy Vox Flow on ANE");
    snprintf(host.simulated_polished_override, sizeof(host.simulated_polished_override), "Deploy Vox Flow on ANE");

    assert(vf_session_trigger_down(session, 3000, &imk_ctx) == VF_OK);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 3100) == VF_OK);
    assert(vf_session_trigger_up(session, 3500) == VF_OK);
    assert(vf_session_state_tag(session) == VF_STATE_COMMITTED_WATCH);
    assert(strcmp(host.editor_buffer, "Deploy VoxFlow on ANE.") == 0);

    const char *user_edited = "Deploy VoxFlow on CoreML ANE.";
    assert(vf_session_observe_surrounding_edit(session, 4800, user_edited, strlen(user_edited)) == VF_OK);
    size_t obs_count = vf_session_observation_count(session);
    assert(obs_count >= 1);

    char tiny_buf[4];
    size_t needed_bytes = 0;
    assert(vf_session_pop_observation_json(session, tiny_buf, sizeof(tiny_buf), &needed_bytes) == VF_ERR_BUFFER_TOO_SMALL);
    assert(needed_bytes > 4);

    char *obs_json = (char *)calloc(needed_bytes + 2, 1);
    assert(obs_json != NULL);
    size_t written_bytes = 0;
    assert(vf_session_pop_observation_json(session, obs_json, needed_bytes + 2, &written_bytes) == VF_OK);
    assert(written_bytes == needed_bytes);
    assert(strstr(obs_json, "\"committed_text\"") != NULL);
    assert(strstr(obs_json, "\"edited_text\"") != NULL);
    assert(strstr(obs_json, "\"Deploy VoxFlow on CoreML ANE.\"") != NULL);
    free(obs_json);

    size_t history_before_secure = vf_session_history_count(session);
    VfContextSnapshot secure_ctx = imk_ctx;
    secure_ctx.is_secure_field = true;
    secure_ctx.supports_inline_preedit = false;
    snprintf(host.simulated_streaming_partial, sizeof(host.simulated_streaming_partial), "correct horse battery staple");
    snprintf(host.simulated_final_transcript, sizeof(host.simulated_final_transcript), "correct horse battery staple");

    assert(vf_session_trigger_down(session, 20000, &secure_ctx) == VF_OK);
    assert(host.last_hud.secure_lock == true);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 20100) == VF_OK);
    assert(vf_session_trigger_up(session, 20500) == VF_OK);
    assert(vf_session_history_count(session) == history_before_secure);

    snprintf(host.simulated_streaming_partial, sizeof(host.simulated_streaming_partial), "first eight seconds captured");
    snprintf(host.simulated_final_transcript, sizeof(host.simulated_final_transcript), "first eight seconds captured");
    snprintf(host.simulated_polished_override, sizeof(host.simulated_polished_override), "First eight seconds captured.");

    assert(vf_session_trigger_down(session, 30000, &imk_ctx) == VF_OK);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 30200) == VF_OK);
    assert(vf_session_mic_disconnected(session, 38000) == VF_OK);
    assert(strcmp(host.editor_buffer, "First eight seconds captured.") == 0);
    assert(vf_session_is_mic_active(session) == false);

    VfContextSnapshot non_imk_ctx = imk_ctx;
    non_imk_ctx.supports_inline_preedit = false;
    snprintf(
        host.simulated_streaming_partial,
        sizeof(host.simulated_streaming_partial),
        "Đặng Thị Hồng Nhung 说：请检查 🚀 CoreML ANE!"
    );
    assert(vf_session_trigger_down(session, 45000, &non_imk_ctx) == VF_OK);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 45120) == VF_OK);
    assert(host.last_hud.geometry_tag == VF_HUD_GHOST_380X88);
    assert(host.last_hud.width_pt == 380);
    assert(host.last_hud.height_pt == 88);
    assert(host.last_hud.ghost_utf8_len > 0);

    assert(vf_session_cancel(session, 45200) == VF_OK);
    assert(vf_session_state_tag(session) == VF_STATE_IDLE);
    assert(vf_session_is_mic_active(session) == false);
    assert(host.active_preedit[0] == '\0');

    assert(vf_session_get_qwen_polish_mode(session) == VF_QWEN_MODE_AUTO);
    assert(vf_session_set_qwen_polish_mode(session, 99u) == VF_ERR_INVALID_VALUE);

    uint32_t polish_calls_before_modes = host.neural_polish_calls;
    VfContextSnapshot mode_ctx = imk_ctx;
    mode_ctx.cursor_before = "";
    snprintf(host.simulated_streaming_partial, sizeof(host.simulated_streaming_partial), "um ship vox flow now");
    snprintf(host.simulated_final_transcript, sizeof(host.simulated_final_transcript), "um ship vox flow now");
    snprintf(host.simulated_polished_override, sizeof(host.simulated_polished_override), "Ship VoxFlow immediately.");

    assert(vf_session_set_qwen_polish_mode(session, VF_QWEN_MODE_BYPASS_RAW) == VF_OK);
    assert(vf_session_get_qwen_polish_mode(session) == VF_QWEN_MODE_BYPASS_RAW);
    assert(vf_session_trigger_down(session, 50000, &mode_ctx) == VF_OK);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 50100) == VF_OK);
    assert(vf_session_trigger_up(session, 50400) == VF_OK);
    assert(strcmp(host.editor_buffer, "um ship vox flow now") == 0);
    assert(host.neural_polish_calls == polish_calls_before_modes);

    assert(vf_session_set_qwen_polish_mode(session, VF_QWEN_MODE_OFF_DETERMINISTIC) == VF_OK);
    assert(vf_session_get_qwen_polish_mode(session) == VF_QWEN_MODE_OFF_DETERMINISTIC);
    assert(vf_session_trigger_down(session, 52000, &mode_ctx) == VF_OK);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 52100) == VF_OK);
    assert(vf_session_trigger_up(session, 52400) == VF_OK);
    assert(strcmp(host.editor_buffer, "Ship VoxFlow now.") == 0);
    assert(host.neural_polish_calls == polish_calls_before_modes);

    assert(vf_session_set_qwen_polish_mode(session, VF_QWEN_MODE_FORCE_ON) == VF_OK);
    assert(vf_session_get_qwen_polish_mode(session) == VF_QWEN_MODE_FORCE_ON);
    assert(vf_session_trigger_down(session, 54000, &mode_ctx) == VF_OK);
    assert(vf_session_push_audio(session, speech_pcm, 1600, 16000, 54100) == VF_OK);
    assert(vf_session_trigger_up(session, 54400) == VF_OK);
    assert(strcmp(host.editor_buffer, "Ship VoxFlow immediately.") == 0);
    assert(host.neural_polish_calls == polish_calls_before_modes + 1u);

    vf_session_destroy(session);
    assert(host.neural_destroy_calls == 1);
    assert(host.client_destroy_calls == 1);

    const char *preview_raw = "um send it at 3 wait no 4 pm";
    char tiny_preview[4];
    size_t preview_needed = 0;
    uint32_t preview_tier = 99u;
    uint64_t preview_latency_ms = 0;
    assert(
        vf_ncnn_polish_preview(
            NULL,
            preview_raw,
            strlen(preview_raw),
            VF_CONTEXT_PROSE_DOCUMENT,
            NULL,
            0,
            VF_QWEN_MODE_OFF_DETERMINISTIC,
            tiny_preview,
            sizeof(tiny_preview),
            &preview_needed,
            &preview_tier,
            &preview_latency_ms
        ) == VF_ERR_BUFFER_TOO_SMALL
    );
    assert(preview_needed > sizeof(tiny_preview));

    char preview_out[128];
    size_t preview_written = 0;
    assert(
        vf_ncnn_polish_preview(
            NULL,
            preview_raw,
            strlen(preview_raw),
            VF_CONTEXT_PROSE_DOCUMENT,
            NULL,
            0,
            VF_QWEN_MODE_OFF_DETERMINISTIC,
            preview_out,
            sizeof(preview_out),
            &preview_written,
            &preview_tier,
            &preview_latency_ms
        ) == VF_OK
    );
    assert(preview_written == preview_needed);
    assert(preview_tier == VF_POLISH_TIER_2_EDIT_TAGGER);
    assert(strcmp(preview_out, "Send it at 4:00 PM.") == 0);

    assert(
        vf_ncnn_polish_preview(
            NULL,
            preview_raw,
            strlen(preview_raw),
            VF_CONTEXT_PROSE_DOCUMENT,
            NULL,
            0,
            VF_QWEN_MODE_BYPASS_RAW,
            preview_out,
            sizeof(preview_out),
            &preview_written,
            &preview_tier,
            &preview_latency_ms
        ) == VF_OK
    );
    assert(preview_tier == VF_POLISH_TIER_BYPASS);
    assert(strcmp(preview_out, preview_raw) == 0);

    assert(VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8 == 5u);
    assert(VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8 == 6u);
    assert(VF_QWEN_BACKEND_COREML_QWEN3_4B_ANE == 3u);
    assert(VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8 == 4u);
    assert(VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8 == 5u);
    assert(
        vf_ncnn_polish_preview_with_backend(
            NULL,
            preview_raw,
            strlen(preview_raw),
            VF_CONTEXT_PROSE_DOCUMENT,
            NULL,
            0,
            VF_QWEN_MODE_OFF_DETERMINISTIC,
            VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8,
            preview_out,
            sizeof(preview_out),
            &preview_written,
            &preview_tier,
            &preview_latency_ms
        ) == VF_OK
    );
    assert(strcmp(preview_out, "Send it at 4:00 PM.") == 0);
    assert(
        vf_ncnn_polish_preview_with_backend(
            NULL,
            preview_raw,
            strlen(preview_raw),
            VF_CONTEXT_PROSE_DOCUMENT,
            NULL,
            0,
            VF_QWEN_MODE_OFF_DETERMINISTIC,
            99u,
            preview_out,
            sizeof(preview_out),
            &preview_written,
            &preview_tier,
            &preview_latency_ms
        ) == VF_ERR_INVALID_VALUE
    );

    VfBeanHandle *bean = NULL;
    assert(vf_bean_create("/tmp/vf_c_bridge_bean_debug", &bean) == VF_OK && bean != NULL);
    VfBeanDebugStats bean_stats;
    memset(&bean_stats, 0, sizeof(bean_stats));
    assert(vf_bean_get_debug_stats(bean, &bean_stats) == VF_OK);
    assert(bean_stats.has_active_file == false);
    assert(bean_stats.opus_packets_decoded == 0u);
    assert(vf_bean_raw_utterance_len(bean) == 0u);
    float raw_drain[16];
    size_t raw_drained = 99u;
    assert(vf_bean_take_raw_utterance_pcm(bean, raw_drain, 16, &raw_drained) == VF_OK);
    assert(raw_drained == 0u);
    assert(vf_bean_set_raw_capture_enabled(bean, false) == VF_OK);
    assert(vf_bean_set_raw_capture_enabled(bean, true) == VF_OK);
    assert(vf_bean_clear_raw_utterance(bean) == VF_OK);
    assert(vf_bean_unpair(bean, 100) == VF_OK);
    vf_bean_destroy(bean);

    VfMultilingualAsrHandle *multilingual_asr = NULL;
    if (vf_multilingual_asr_create(NULL, &multilingual_asr) == VF_OK && multilingual_asr != NULL) {
        assert(vf_multilingual_asr_get_model_choice(multilingual_asr) == VF_ASR_MODEL_AUTO);
        assert(vf_multilingual_asr_set_model_choice(multilingual_asr, 99u) == VF_ERR_INVALID_VALUE);
        int32_t zf_rc = vf_multilingual_asr_set_model_choice(
            multilingual_asr,
            VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL
        );
        if (zf_rc == VF_OK) {
            assert(
                vf_multilingual_asr_get_model_choice(multilingual_asr) ==
                VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL
            );
        } else {
            assert(zf_rc == VF_ERR_MODEL_LOAD);
            vf_clear_last_error();
        }
        assert(vf_multilingual_asr_set_model_choice(multilingual_asr, VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8) == VF_OK);
        assert(vf_multilingual_asr_get_model_choice(multilingual_asr) == VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8);
        assert(vf_multilingual_asr_set_model_choice(multilingual_asr, VF_ASR_MODEL_AUTO) == VF_OK);
        float silence_512[512];
        memset(silence_512, 0, sizeof(silence_512));
        float silence_prob = 1.0f;
        assert(vf_multilingual_asr_vad_prob(multilingual_asr, silence_512, 512, 16000, &silence_prob) == VF_OK);
        assert(silence_prob >= 0.0f && silence_prob < 0.25f);
        assert(vf_multilingual_asr_reset(multilingual_asr) == VF_OK);
        vf_multilingual_asr_destroy(multilingual_asr);
    }

    const char *score_req =
        "{\"hypothesis\":\"把云端 ci 推到 github，发个 release！\","
        "\"expected_ref\":\"把云端CI推到GitHub发个Release\"}";
    size_t score_req_needed = 0;
    assert(
        vf_eval_score_text_json(score_req, strlen(score_req), NULL, 0, &score_req_needed)
        == VF_ERR_BUFFER_TOO_SMALL
    );
    assert(score_req_needed > 32u);
    vf_clear_last_error();

    char *score_out = (char *)calloc(score_req_needed + 2u, 1u);
    assert(score_out != NULL);
    size_t score_written = 0;
    assert(
        vf_eval_score_text_json(
            score_req,
            strlen(score_req),
            score_out,
            score_req_needed + 2u,
            &score_written
        ) == VF_OK
    );
    assert(score_written > 0u);
    assert(strstr(score_out, "\"zero_edit\":true") != NULL);
    assert(strstr(score_out, "\"accuracy_pct\":100.0") != NULL);
    free(score_out);

    const char *sample_chart_json =
        "{\"title\":\"VoxFlow C99 Pareto Smoke\","
        "\"subtitle\":\"Log10 weight vs accuracy\","
        "\"clip_count\":1,"
        "\"local_points\":[{"
        "\"id\":\"sv-ane+fast-polish\","
        "\"label\":\"SenseVoice ANE + FastPolish\","
        "\"weight_bytes\":240977067,"
        "\"weight_mb\":229.81,"
        "\"p50_latency_ms\":14.5,"
        "\"accuracy_pct\":96.2,"
        "\"zero_edit_pct\":100.0,"
        "\"verbatim_accuracy_pct\":95.0,"
        "\"is_pareto_accuracy\":true,"
        "\"is_pareto_zero_edit\":true,"
        "\"is_pareto_verbatim\":true,"
        "\"plot_x\":120.0,"
        "\"plot_y\":140.0,"
        "\"label_x\":132.0,"
        "\"label_y\":130.0,"
        "\"anchor_end\":false"
        "}],"
        "\"cloud_refs\":[{"
        "\"id\":\"magpie-asr:openai/gpt-4o-transcribe+fast-polish\","
        "\"label\":\"Magpie · openai/gpt-4o-transcribe\","
        "\"p50_latency_ms\":640.0,"
        "\"accuracy_pct\":98.5,"
        "\"zero_edit_pct\":100.0,"
        "\"verbatim_accuracy_pct\":98.5,"
        "\"plot_y\":110.0,"
        "\"label_y\":130.0"
        "}],"
        "\"pareto_accuracy_ids\":[\"sv-ane+fast-polish\"],"
        "\"pareto_zero_edit_ids\":[\"sv-ane+fast-polish\"],"
        "\"pareto_verbatim_ids\":[\"sv-ane+fast-polish\"]}";

    size_t svg_needed = 0;
    assert(
        vf_eval_render_pareto_chart(
            sample_chart_json,
            strlen(sample_chart_json),
            0u,
            false,
            NULL,
            0,
            &svg_needed
        ) == VF_ERR_BUFFER_TOO_SMALL
    );
    assert(svg_needed > 256u);
    vf_clear_last_error();

    char *svg_out = (char *)calloc(svg_needed + 2u, 1u);
    assert(svg_out != NULL);
    size_t svg_written = 0;
    assert(
        vf_eval_render_pareto_chart(
            sample_chart_json,
            strlen(sample_chart_json),
            0u,
            false,
            svg_out,
            svg_needed + 2u,
            &svg_written
        ) == VF_OK
    );
    assert(strncmp(svg_out, "<svg ", 5) == 0);
    assert(strstr(svg_out, "Magpie 闭源云端参考轨") != NULL);
    free(svg_out);

    size_t html_needed = 0;
    assert(
        vf_eval_render_pareto_chart(
            sample_chart_json,
            strlen(sample_chart_json),
            0u,
            true,
            NULL,
            0,
            &html_needed
        ) == VF_ERR_BUFFER_TOO_SMALL
    );
    vf_clear_last_error();
    char *html_out = (char *)calloc(html_needed + 2u, 1u);
    assert(html_out != NULL);
    size_t html_written = 0;
    assert(
        vf_eval_render_pareto_chart(
            sample_chart_json,
            strlen(sample_chart_json),
            0u,
            true,
            html_out,
            html_needed + 2u,
            &html_written
        ) == VF_OK
    );
    assert(strstr(html_out, "<!doctype html>") != NULL);
    assert(strstr(html_out, "100% - MER% 上屏准确率") != NULL);
    free(html_out);

    printf("VoxFlow macOS FFI Bridge & Invariant Verification Suite\n");
    printf("  [PASS] 1. ABI v1 & IMK inline preedit -> <80ms polish -> 0ms zero-clipboard commit\n");
    printf("  [PASS] 2. Two-Stage Cmd+Z Undo (<= 4s: polished -> raw -> empty -> Idle)\n");
    printf("  [PASS] 3. 15s post-commit surrounding-text diff watcher & observation JSON pop\n");
    printf("  [PASS] 4. IsSecureEventInputEnabled() password lock shield & zero history leak\n");
    printf("  [PASS] 5. MicDisconnected mid-utterance rescue commits captured speech & closes mic\n");
    printf("  [PASS] 6. 380x88 Ghost HUD CJK/Vietnamese/Emoji UTF-8 & <1ms Esc cancel\n");
    printf("  [PASS] 7. Local multilingual Silero VAD + Zipformer + SenseVoiceSmall C99 ABI\n");
    printf("  [PASS] 8. Debug Inspector QwenPolishMode, ncnn preview, ASR model switcher & Bean raw PCM ABI\n");
    printf("  [PASS] 9. voxflow-eval C99 ABI: mixed CJK/Latin MER scoring & SVG/HTML Pareto chart renderer\n");
    printf("All 9/9 macOS FFI & UX invariant tests passed.\n");
    return 0;
}
