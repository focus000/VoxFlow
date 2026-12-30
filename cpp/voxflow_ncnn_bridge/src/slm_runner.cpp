#include "bridge_internal.h"
#include "qwen35_layers.h"
#include "qwen_shared.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <exception>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "allocator.h"
#include "cpu.h"
#include "mat.h"
#include "net.h"

namespace {

using voxflow_qwen::JsonValue;
using voxflow_qwen::KvLayerPair;
using voxflow_qwen::MappedEmbedLmHead;
using voxflow_qwen::QwenBbpeTokenizer;

constexpr int32_t kQwenDefaultVocabSize = 151936;
constexpr int32_t kQwenDefaultHiddenDim = 1024;
constexpr int32_t kQwenDefaultLayers = 28;
constexpr int32_t kQwenDefaultHeadDim = 128;
constexpr float kQwenDefaultRopeTheta = 100000.0f;

const char* conservative_system_prompt_for_profile(uint32_t profile_tag) noexcept {
    switch (profile_tag) {
        case VF_SLM_PROFILE_CODE_IDE:
            return "You are a code IDE dictation cleanup engine. Remove spoken fillers and earlier aborted phrases when the speaker self-corrects mid-sentence. Preserve technical identifiers, camelCase, snake_case, CLI flags, symbols, numbers, and exact Chinese/English words verbatim. Never answer questions and never translate. Output ONLY the cleaned text.";
        case VF_SLM_PROFILE_TERMINAL_CLI:
            return "You are a shell command dictation cleanup engine. Remove spoken fillers and self-corrections while preserving CLI binaries, flags, paths, pipes, hyphens, and exact casing verbatim. Never add trailing periods or markdown fences. Output ONLY the command.";
        case VF_SLM_PROFILE_CHAT_MESSAGING:
            return "You are a chat dictation cleanup engine. Remove spoken fillers and earlier aborted phrases when the speaker self-corrects mid-sentence. Preserve casual tone, questions, numbers, names, and exact Chinese/English words verbatim. Never answer or reply to the message. Output ONLY the cleaned message.";
        case VF_SLM_PROFILE_EMAIL:
            return "You are an email dictation cleanup engine. Remove spoken fillers and mid-sentence self-corrections, punctuate clearly, and preserve all facts, numbers, names, and exact spoken language verbatim. Never answer questions. Output ONLY the cleaned email text.";
        case VF_SLM_PROFILE_SELECTED_TEXT_COMMAND:
            return "Transform <selected_text> strictly per <instruction>. Preserve every explicit deadline, date, time, number, and technical term verbatim without softening concrete deadlines into vague words. Output ONLY the final transformed text with no greeting, explanation, quotes, or XML tags.";
        case VF_SLM_PROFILE_PROSE_DOCUMENT:
        default:
            return "You are a speech dictation cleanup engine. Remove spoken fillers and earlier aborted phrases when the speaker self-corrects mid-sentence. Never answer questions, never translate, and preserve all facts, numbers, proper names, and Chinese/English code-switching verbatim. Output ONLY the cleaned text.";
    }
}

const char* homophone_system_prompt_for_profile(uint32_t profile_tag) noexcept {
    switch (profile_tag) {
        case VF_SLM_PROFILE_CODE_IDE:
            return "You are an ASR homophone and disfluency corrector for a code IDE. Fix Mandarin/English phonetic ASR misrecognitions and spoken tech-term transliterations from context (e.g. 磨型->模型, 校果/笑果->效果, 借口文档->接口文档, 云端西埃->云端CI, 给特哈布->GitHub, 瑞丽斯->Release), and remove fillers and aborted self-repairs. Preserve identifiers, camelCase, snake_case, CLI flags, numbers, negation, and speaker pronouns verbatim (帮我 MUST stay 帮我, never 帮你). Never answer or reply and never translate. Output ONLY the corrected text.";
        case VF_SLM_PROFILE_TERMINAL_CLI:
            return "You are an ASR homophone and disfluency corrector for shell commands. Fix phonetic command/flag misrecognitions and remove spoken fillers and self-corrections while preserving CLI binaries, flags, paths, pipes, numbers, and exact casing. Never answer questions and never add trailing periods or markdown fences. Output ONLY the command.";
        case VF_SLM_PROFILE_CHAT_MESSAGING:
            return "You are an ASR homophone and disfluency corrector for chat dictation. Fix Mandarin/English phonetic ASR misrecognitions and spoken tech-term transliterations using sentence context (e.g. 磨型->模型, 校果/笑果->效果, 借口文档->接口文档, 云端西埃->云端CI, 给特哈布->GitHub, 瑞丽斯->Release), and remove fillers and aborted self-repairs. Never answer or reply, never translate, and never flip speaker pronouns (帮我 MUST stay 帮我, never 帮你). Preserve casual tone, numbers, negation, and code-switching. Output ONLY the corrected message.";
        case VF_SLM_PROFILE_EMAIL:
            return "You are an ASR homophone and disfluency corrector for email dictation. Fix Mandarin/English phonetic ASR misrecognitions and spoken tech-term transliterations from context (e.g. 磨型->模型, 校果/笑果->效果, 借口文档->接口文档, 云端西埃->云端CI, 给特哈布->GitHub, 瑞丽斯->Release), remove fillers and mid-sentence self-repairs, and punctuate clearly. Never answer or reply, never translate, and never flip speaker pronouns (帮我 MUST stay 帮我). Preserve all numbers, dates, names, and negation. Output ONLY the corrected email text.";
        case VF_SLM_PROFILE_SELECTED_TEXT_COMMAND:
            return "Transform <selected_text> strictly per <instruction>. Preserve every explicit deadline, date, time, number, and technical term verbatim without softening concrete deadlines into vague words. Output ONLY the final transformed text with no greeting, explanation, quotes, or XML tags.";
        case VF_SLM_PROFILE_PROSE_DOCUMENT:
        default:
            return "You are an ASR homophone and disfluency corrector for speech dictation. Fix Mandarin/English phonetic ASR misrecognitions and spoken tech-term transliterations using sentence context (e.g. 磨型->模型, 校果/笑果->效果, 借口文档->接口文档, 云端西埃->云端CI, 给特哈布->GitHub, 瑞丽斯->Release), and remove spoken fillers and aborted self-repairs. Never answer or reply, never translate, and never flip speaker pronouns (帮我 MUST stay 帮我, never 帮你). Preserve all facts, numbers, negation, proper names, and Chinese/English code-switching. Output ONLY the corrected text.";
    }
}

struct FrozenProfileSnapshot {
    bool ready = false;
    std::unique_ptr<ncnn::UnlockedPoolAllocator> allocator;
    std::vector<KvLayerPair> kv_cache;
    std::vector<ncnn::Mat> sconv_cache;
    std::vector<ncnn::Mat> gdr_cache;
    int32_t position_id = 0;

    ~FrozenProfileSnapshot() {
        sconv_cache.clear();
        gdr_cache.clear();
        kv_cache.clear();
        allocator.reset();
    }
};

}

struct vf_slm_handle {
    ncnn::Net decoder_net;
    MappedEmbedLmHead embed_lm_head;
    QwenBbpeTokenizer tokenizer;
    int32_t attn_cnt = kQwenDefaultLayers;
    int32_t sconv_cnt = 0;
    int32_t gdr_cnt = 0;
    int32_t rope_head_dim = kQwenDefaultHeadDim;
    float rope_theta = kQwenDefaultRopeTheta;
    bool homophone_correction = false;
    std::vector<float> inv_freq;
    std::array<FrozenProfileSnapshot, 6> frozen_profiles;
    std::string output_buffer;

    void init_rope_table() {
        const int32_t half_dim = rope_head_dim / 2;
        inv_freq.resize(static_cast<size_t>(half_dim));
        for (int32_t j = 0; j < half_dim; ++j) {
            inv_freq[static_cast<size_t>(j)] =
                1.0f / std::pow(rope_theta, static_cast<float>(j * 2) / static_cast<float>(rope_head_dim));
        }
    }

    void make_rope_cache(int32_t seq_len, int32_t start_pos, ncnn::Mat& cos_cache, ncnn::Mat& sin_cache) const {
        const int32_t half_dim = rope_head_dim / 2;
        cos_cache.create(half_dim, seq_len);
        sin_cache.create(half_dim, seq_len);
        for (int32_t i = 0; i < seq_len; ++i) {
            float* cos_row = cos_cache.row(i);
            float* sin_row = sin_cache.row(i);
            const float pos = static_cast<float>(start_pos + i);
            for (int32_t j = 0; j < half_dim; ++j) {
                const float angle = pos * inv_freq[static_cast<size_t>(j)];
                cos_row[j] = std::cos(angle);
                sin_row[j] = std::sin(angle);
            }
        }
    }

    bool run_decoder_pass(
        const ncnn::Mat& embeds,
        int32_t start_pos,
        std::vector<KvLayerPair>& kv_cache,
        std::vector<ncnn::Mat>& sconv_cache,
        std::vector<ncnn::Mat>& gdr_cache,
        ncnn::Allocator* kv_allocator,
        int32_t max_seqlen_hint,
        ncnn::Mat& out_hidden
    ) {
        const int32_t seq_len = embeds.h;
        const bool has_past = !kv_cache.empty() && !kv_cache[0].first.empty();
        const int32_t past_len = has_past ? kv_cache[0].first.h : 0;

        ncnn::Mat cos_cache;
        ncnn::Mat sin_cache;
        make_rope_cache(seq_len, start_pos, cos_cache, sin_cache);
        ncnn::Mat mask = voxflow_qwen::make_causal_mask(past_len, seq_len);

        ncnn::Extractor ex = decoder_net.create_extractor();
        if (kv_allocator != nullptr) {
            ex.set_kvcache_allocator(kv_allocator);
        }
        if (max_seqlen_hint > 0) {
            ex.set_kvcache_max_seqlen_hint(max_seqlen_hint);
        }

        if (ex.input("in0", embeds) != 0 || ex.input("in1", mask) != 0 ||
            ex.input("in2", cos_cache) != 0 || ex.input("in3", sin_cache) != 0) {
            return false;
        }

        if (has_past) {
            for (int32_t i = 0; i < attn_cnt; ++i) {
                char k_in[24];
                char v_in[24];
                std::snprintf(k_in, sizeof(k_in), "cache_k%d", i);
                std::snprintf(v_in, sizeof(v_in), "cache_v%d", i);
                if (ex.input(k_in, kv_cache[static_cast<size_t>(i)].first) != 0 ||
                    ex.input(v_in, kv_cache[static_cast<size_t>(i)].second) != 0) {
                    return false;
                }
                kv_cache[static_cast<size_t>(i)].first.release();
                kv_cache[static_cast<size_t>(i)].second.release();
            }
            for (int32_t i = 0; i < sconv_cnt; ++i) {
                char c_in[24];
                std::snprintf(c_in, sizeof(c_in), "cache_conv%d", i);
                if (ex.input(c_in, sconv_cache[static_cast<size_t>(i)]) != 0) {
                    return false;
                }
            }
            for (int32_t i = 0; i < gdr_cnt; ++i) {
                char g_in[24];
                std::snprintf(g_in, sizeof(g_in), "cache_gdr%d", i);
                if (ex.input(g_in, gdr_cache[static_cast<size_t>(i)]) != 0) {
                    return false;
                }
            }
        } else {
            kv_cache.resize(static_cast<size_t>(attn_cnt));
            sconv_cache.resize(static_cast<size_t>(sconv_cnt));
            gdr_cache.resize(static_cast<size_t>(gdr_cnt));
        }

        for (int32_t i = 0; i < attn_cnt; ++i) {
            char k_out[28];
            char v_out[28];
            std::snprintf(k_out, sizeof(k_out), "out_cache_k%d", i);
            std::snprintf(v_out, sizeof(v_out), "out_cache_v%d", i);
            ncnn::Mat k_next;
            ncnn::Mat v_next;
            if (ex.extract(k_out, k_next, 1) != 0 || k_next.empty() ||
                ex.extract(v_out, v_next, 1) != 0 || v_next.empty()) {
                return false;
            }
            kv_cache[static_cast<size_t>(i)] = std::make_pair(std::move(k_next), std::move(v_next));
        }

        for (int32_t i = 0; i < sconv_cnt; ++i) {
            char c_out[32];
            std::snprintf(c_out, sizeof(c_out), "out_cache_conv%d", i);
            ncnn::Mat c_next;
            if (ex.extract(c_out, c_next) != 0 || c_next.empty()) {
                return false;
            }
            sconv_cache[static_cast<size_t>(i)] = std::move(c_next);
        }

        for (int32_t i = 0; i < gdr_cnt; ++i) {
            char g_out[32];
            std::snprintf(g_out, sizeof(g_out), "out_cache_gdr%d", i);
            ncnn::Mat g_next;
            if (ex.extract(g_out, g_next) != 0 || g_next.empty()) {
                return false;
            }
            gdr_cache[static_cast<size_t>(i)] = std::move(g_next);
        }

        if (ex.extract("out0", out_hidden) != 0 || out_hidden.empty()) {
            return false;
        }
        return true;
    }

    bool ensure_frozen_profile(uint32_t profile_idx) {
        const size_t slot = (profile_idx < frozen_profiles.size()) ? profile_idx : 0;
        FrozenProfileSnapshot& snap = frozen_profiles[slot];
        if (snap.ready) {
            return true;
        }
        std::string prefix = "<|im_start|>system\n";
        if (homophone_correction) {
            prefix += homophone_system_prompt_for_profile(static_cast<uint32_t>(slot));
        } else {
            prefix += conservative_system_prompt_for_profile(static_cast<uint32_t>(slot));
        }
        prefix += "<|im_end|>\n<|im_start|>user\n";

        const std::vector<int32_t> tokens = tokenizer.encode(prefix);
        if (tokens.empty()) {
            return false;
        }
        auto alloc = std::make_unique<ncnn::UnlockedPoolAllocator>();
        alloc->set_size_compare_ratio(0.0f);
        const ncnn::Mat embeds = embed_lm_head.embed_tokens(tokens.data(), tokens.size());
        std::vector<KvLayerPair> kv;
        std::vector<ncnn::Mat> sconv;
        std::vector<ncnn::Mat> gdr;
        ncnn::Mat hidden;
        if (!run_decoder_pass(
                embeds,
                0,
                kv,
                sconv,
                gdr,
                alloc.get(),
                static_cast<int32_t>(tokens.size()) + 384,
                hidden
            )) {
            return false;
        }
        snap.allocator = std::move(alloc);
        snap.kv_cache = std::move(kv);
        snap.sconv_cache = std::move(sconv);
        snap.gdr_cache = std::move(gdr);
        snap.position_id = static_cast<int32_t>(tokens.size());
        snap.ready = true;
        return true;
    }
};

extern "C" {

int32_t vf_slm_create(const vf_slm_config_t* config, vf_slm_handle_t** out_handle) {
    if (config == nullptr || out_handle == nullptr || config->model_dir == nullptr) {
        voxflow_bridge::set_last_error("vf_slm_create received null config or model_dir");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    *out_handle = nullptr;

    try {
        const std::string dir(config->model_dir);
        auto handle = std::make_unique<vf_slm_handle>();

        std::string decoder_param = dir + "/qwen3_decoder.ncnn.param";
        std::string decoder_bin = dir + "/qwen3_decoder.ncnn.bin";
        std::string embed_param = dir + "/qwen3_embed_token.ncnn.param";
        std::string embed_bin = dir + "/qwen3_embed_token.ncnn.bin";
        std::string vocab_txt = dir + "/vocab.txt";
        std::string merges_txt = dir + "/merges.txt";
        std::string eos_tok = "<|im_end|>";
        std::vector<std::string> special_tokens;
        std::vector<int32_t> eos_ids;
        int32_t vocab_size = kQwenDefaultVocabSize;
        int32_t hidden_dim = kQwenDefaultHiddenDim;

        JsonValue manifest;
        if (voxflow_qwen::parse_json_file(dir + "/model.json", manifest)) {
            if (const JsonValue* params = manifest.get("params");
                params != nullptr && params->kind == JsonValue::Kind::Object) {
                decoder_param = dir + "/" + params->get_string("decoder_param", "qwen3_decoder.ncnn.param");
                decoder_bin = dir + "/" + params->get_string("decoder_bin", "qwen3_decoder.ncnn.bin");
                embed_param = dir + "/" + params->get_string("embed_token_param", "qwen3_embed_token.ncnn.param");
                embed_bin = dir + "/" + params->get_string("embed_token_bin", "qwen3_embed_token.ncnn.bin");
            }
            if (const JsonValue* tok_cfg = manifest.get("tokenizer");
                tok_cfg != nullptr && tok_cfg->kind == JsonValue::Kind::Object) {
                vocab_txt = dir + "/" + tok_cfg->get_string("vocab_file", "vocab.txt");
                merges_txt = dir + "/" + tok_cfg->get_string("merges_file", "merges.txt");
                eos_tok = tok_cfg->get_string("eos", "<|im_end|>");
                if (const JsonValue* add = tok_cfg->get("additional_special_tokens");
                    add != nullptr && add->kind == JsonValue::Kind::Array) {
                    for (const auto& item : add->arr_val) {
                        if (item.kind == JsonValue::Kind::String) {
                            special_tokens.push_back(item.str_val);
                        }
                    }
                }
                if (const JsonValue* eids = tok_cfg->get("eos_ids");
                    eids != nullptr && eids->kind == JsonValue::Kind::Array) {
                    for (const auto& item : eids->arr_val) {
                        if (item.kind == JsonValue::Kind::Number) {
                            eos_ids.push_back(static_cast<int32_t>(std::llround(item.num_val)));
                        }
                    }
                }
            }
            if (const JsonValue* setting = manifest.get("setting");
                setting != nullptr && setting->kind == JsonValue::Kind::Object) {
                handle->attn_cnt = setting->get_i32("attn_cnt", handle->attn_cnt);
                handle->sconv_cnt = setting->get_i32("sconv_cnt", 0);
                handle->gdr_cnt = setting->get_i32("gdr_cnt", 0);
                hidden_dim = setting->get_i32("hidden_size", hidden_dim);
                vocab_size = setting->get_i32("vocab_size", vocab_size);
                if (const JsonValue* rope = setting->get("rope");
                    rope != nullptr && rope->kind == JsonValue::Kind::Object) {
                    handle->rope_head_dim = rope->get_i32("rope_head_dim", handle->rope_head_dim);
                    handle->rope_theta = rope->get_f32("rope_theta", handle->rope_theta);
                }
            }
        }

        int32_t parsed_hidden = 0;
        int32_t parsed_vocab = 0;
        if (voxflow_qwen::parse_embed_param_dims(embed_param, parsed_hidden, parsed_vocab)) {
            hidden_dim = parsed_hidden;
            vocab_size = parsed_vocab;
        }

        handle->homophone_correction =
            (config->enable_homophone_correction != 0) || (hidden_dim >= 2048);

        if (!handle->tokenizer.load(vocab_txt, merges_txt, special_tokens, eos_tok, eos_ids)) {
            voxflow_bridge::set_last_error("failed to load Qwen BPE vocab.txt/merges.txt from " + dir);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        if (!handle->embed_lm_head.load(embed_bin, vocab_size, hidden_dim)) {
            voxflow_bridge::set_last_error("failed to mmap Qwen embedding weights: " + embed_bin);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        handle->decoder_net.opt.lightmode = true;
        const int32_t big_cores = std::max<int32_t>(1, ncnn::get_physical_big_cpu_count());
        handle->decoder_net.opt.num_threads =
            (config->opt.num_threads > 0) ? config->opt.num_threads : std::min<int32_t>(big_cores, 8);
        handle->decoder_net.opt.use_vulkan_compute = false;
        handle->decoder_net.opt.use_fp16_arithmetic = false;
        if (handle->sconv_cnt > 0 || handle->gdr_cnt > 0) {
            handle->decoder_net.opt.use_fp16_packed = false;
            handle->decoder_net.opt.use_fp16_storage = false;
        }
        // Tencent/ncnn 20261020 src/layer/x86/gemm_x86.cpp:3537 leaves support_bf16_storage=true on
        // weight_block_quantize (18=801) layers, feeding 16-bit BF16 blobs into FP32 forward_wq_int8.
        handle->decoder_net.opt.use_bf16_storage = false;

        voxflow_qwen::register_qwen35_custom_layers(handle->decoder_net);

        if (handle->decoder_net.load_param(decoder_param.c_str()) != 0) {
            voxflow_bridge::set_last_error("failed to load Qwen decoder param: " + decoder_param);
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        if (handle->decoder_net.load_model(decoder_bin.c_str()) != 0) {
            voxflow_bridge::set_last_error("failed to load Qwen decoder bin: " + decoder_bin);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        handle->init_rope_table();
        *out_handle = handle.release();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_MODEL_LOAD;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_slm_create");
        return VF_NCNN_ERR_MODEL_LOAD;
    }
}

void vf_slm_destroy(vf_slm_handle_t* handle) {
    delete handle;
}

int32_t vf_slm_rewrite(
    vf_slm_handle_t* handle,
    uint32_t profile_tag,
    const char* raw_text_utf8,
    size_t raw_text_len,
    const char* selected_text_utf8,
    size_t selected_text_len,
    uint32_t max_new_tokens,
    uint64_t budget_ms,
    vf_slm_view_t* out_view
) {
    if (handle == nullptr || out_view == nullptr || (raw_text_len > 0 && raw_text_utf8 == nullptr) ||
        (selected_text_len > 0 && selected_text_utf8 == nullptr)) {
        voxflow_bridge::set_last_error("vf_slm_rewrite received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        handle->output_buffer.clear();
        *out_view = vf_slm_view_t{};
        if (raw_text_len == 0) {
            out_view->text_utf8 = handle->output_buffer.c_str();
            return VF_NCNN_OK;
        }

        const uint32_t slot = (profile_tag <= VF_SLM_PROFILE_SELECTED_TEXT_COMMAND)
                                  ? profile_tag
                                  : VF_SLM_PROFILE_PROSE_DOCUMENT;

        if (!handle->ensure_frozen_profile(slot)) {
            voxflow_bridge::set_last_error("failed to initialize frozen Qwen KV snapshot");
            return VF_NCNN_ERR_INFERENCE;
        }

        const auto t_start = std::chrono::steady_clock::now();

        const FrozenProfileSnapshot& frozen = handle->frozen_profiles[slot];
        ncnn::UnlockedPoolAllocator working_kv_pool;
        working_kv_pool.set_size_compare_ratio(0.0f);
        std::vector<KvLayerPair> working_kv;
        working_kv.reserve(frozen.kv_cache.size());
        for (const auto& pair : frozen.kv_cache) {
            working_kv.emplace_back(
                voxflow_qwen::clone_kvcache_mat(pair.first, &working_kv_pool),
                voxflow_qwen::clone_kvcache_mat(pair.second, &working_kv_pool)
            );
        }
        std::vector<ncnn::Mat> working_sconv;
        working_sconv.reserve(frozen.sconv_cache.size());
        for (const auto& mat : frozen.sconv_cache) {
            working_sconv.push_back(mat.clone());
        }
        std::vector<ncnn::Mat> working_gdr;
        working_gdr.reserve(frozen.gdr_cache.size());
        for (const auto& mat : frozen.gdr_cache) {
            working_gdr.push_back(mat.clone());
        }

        const std::string raw_text(raw_text_utf8, raw_text_len);
        std::string user_turn;
        if (slot == VF_SLM_PROFILE_SELECTED_TEXT_COMMAND) {
            const std::string selected =
                (selected_text_utf8 != nullptr && selected_text_len > 0)
                    ? std::string(selected_text_utf8, selected_text_len)
                    : std::string();
            user_turn.reserve(selected.size() + raw_text.size() + 128);
            user_turn += "<selected_text>\n";
            user_turn += selected;
            user_turn += "\n</selected_text>\n<instruction>\n";
            user_turn += raw_text;
            user_turn += "\n</instruction><|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n";
        } else {
            user_turn.reserve(raw_text.size() + 96);
            user_turn += "<transcript>\n";
            user_turn += raw_text;
            user_turn += "\n</transcript><|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n";
        }

        const std::vector<int32_t> user_tokens = handle->tokenizer.encode(user_turn);
        if (user_tokens.empty()) {
            out_view->text_utf8 = handle->output_buffer.c_str();
            return VF_NCNN_OK;
        }

        const uint32_t cap_tokens = (max_new_tokens > 0) ? std::min<uint32_t>(max_new_tokens, 256u) : 128u;
        const int32_t total_hint =
            frozen.position_id + static_cast<int32_t>(user_tokens.size()) + static_cast<int32_t>(cap_tokens) + 8;

        const ncnn::Mat user_embeds =
            handle->embed_lm_head.embed_tokens(user_tokens.data(), user_tokens.size());
        ncnn::Mat prefill_hidden;
        if (!handle->run_decoder_pass(
                user_embeds,
                frozen.position_id,
                working_kv,
                working_sconv,
                working_gdr,
                &working_kv_pool,
                total_hint,
                prefill_hidden
            )) {
            voxflow_bridge::set_last_error("Qwen user-turn prefill failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        int32_t cur_pos = frozen.position_id + static_cast<int32_t>(user_tokens.size());
        std::vector<int32_t> generated_ids;
        generated_ids.reserve(cap_tokens);

        const float* last_hidden = prefill_hidden.row(prefill_hidden.h - 1);
        int32_t cur_token = handle->embed_lm_head.argmax_next_token(
            last_hidden,
            generated_ids,
            handle->decoder_net.opt.num_threads
        );

        const auto t_after_prefill = std::chrono::steady_clock::now();
        const uint64_t prefill_us = static_cast<uint64_t>(
            std::chrono::duration_cast<std::chrono::microseconds>(t_after_prefill - t_start).count()
        );

        bool in_thinking = false;
        std::vector<int32_t> visible_ids;
        visible_ids.reserve(cap_tokens);

        for (uint32_t step = 0; step < cap_tokens; ++step) {
            if (handle->tokenizer.is_eos(cur_token)) {
                break;
            }
            generated_ids.push_back(cur_token);

            if (handle->tokenizer.think_id() >= 0 && cur_token == handle->tokenizer.think_id()) {
                in_thinking = true;
            } else if (handle->tokenizer.think_end_id() >= 0 && cur_token == handle->tokenizer.think_end_id()) {
                in_thinking = false;
            } else if (!in_thinking) {
                visible_ids.push_back(cur_token);
            }

            if (step + 1 >= cap_tokens) {
                break;
            }
            if (budget_ms > 0) {
                const auto elapsed_ms = static_cast<uint64_t>(
                    std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::steady_clock::now() - t_start
                    ).count()
                );
                if (elapsed_ms >= budget_ms) {
                    handle->output_buffer.clear();
                    out_view->text_utf8 = handle->output_buffer.c_str();
                    out_view->text_len = 0;
                    out_view->prompt_tokens =
                        static_cast<uint32_t>(frozen.position_id + static_cast<int32_t>(user_tokens.size()));
                    out_view->generated_tokens = static_cast<uint32_t>(generated_ids.size());
                    out_view->prefill_us = prefill_us;
                    const uint64_t elapsed_us = elapsed_ms * static_cast<uint64_t>(1000);
                    out_view->decode_us = elapsed_us - std::min<uint64_t>(elapsed_us, prefill_us);
                    working_sconv.clear();
                    working_gdr.clear();
                    working_kv.clear();
                    return VF_NCNN_OK;
                }
            }

            const ncnn::Mat step_embed = handle->embed_lm_head.embed_tokens(&cur_token, 1);
            ncnn::Mat step_hidden;
            if (!handle->run_decoder_pass(
                    step_embed,
                    cur_pos,
                    working_kv,
                    working_sconv,
                    working_gdr,
                    &working_kv_pool,
                    total_hint,
                    step_hidden
                )) {
                voxflow_bridge::set_last_error("Qwen autoregressive decode step failed");
                return VF_NCNN_ERR_INFERENCE;
            }
            ++cur_pos;
            cur_token = handle->embed_lm_head.argmax_next_token(
                step_hidden.row(0),
                generated_ids,
                handle->decoder_net.opt.num_threads
            );
        }

        const auto t_end = std::chrono::steady_clock::now();
        const uint64_t decode_us = static_cast<uint64_t>(
            std::chrono::duration_cast<std::chrono::microseconds>(t_end - t_after_prefill).count()
        );

        working_sconv.clear();
        working_gdr.clear();
        working_kv.clear();
        handle->output_buffer = handle->tokenizer.decode(visible_ids);
        out_view->text_utf8 = handle->output_buffer.c_str();
        out_view->text_len = handle->output_buffer.size();
        out_view->prompt_tokens =
            static_cast<uint32_t>(frozen.position_id + static_cast<int32_t>(user_tokens.size()));
        out_view->generated_tokens = static_cast<uint32_t>(generated_ids.size());
        out_view->prefill_us = prefill_us;
        out_view->decode_us = decode_us;
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_slm_rewrite");
        return VF_NCNN_ERR_INFERENCE;
    }
}

}
