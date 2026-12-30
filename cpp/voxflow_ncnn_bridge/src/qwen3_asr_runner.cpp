#include "bridge_internal.h"
#include "qwen35_layers.h"
#include "qwen_shared.h"
#include "wq801_repair_quantizer.h"

#include <algorithm>
#include <cctype>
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

std::vector<float> resample_pcm_linear(const float* pcm, size_t count, uint32_t src_hz, uint32_t dst_hz) {
    if (count == 0 || pcm == nullptr) {
        return {};
    }
    if (src_hz == dst_hz || src_hz == 0 || dst_hz == 0) {
        return std::vector<float>(pcm, pcm + count);
    }
    const double ratio = static_cast<double>(dst_hz) / static_cast<double>(src_hz);
    const size_t out_len = std::max<size_t>(
        1,
        static_cast<size_t>(std::llround(static_cast<double>(count) * ratio))
    );
    std::vector<float> out(out_len, 0.0f);
    for (size_t i = 0; i < out_len; ++i) {
        const double src_pos = static_cast<double>(i) / ratio;
        const size_t idx0 = std::min<size_t>(count - 1, static_cast<size_t>(src_pos));
        const size_t idx1 = std::min<size_t>(count - 1, idx0 + 1);
        const float frac = static_cast<float>(src_pos - static_cast<double>(idx0));
        out[i] = pcm[idx0] * (1.0f - frac) + pcm[idx1] * frac;
    }
    return out;
}

int32_t feat_out_len(int32_t n) noexcept {
    auto fdiv = [](int32_t a, int32_t b) noexcept {
        int32_t q = a / b;
        if ((a % b != 0) && ((a < 0) != (b < 0))) {
            --q;
        }
        return q;
    };
    const int32_t leave = n % 100;
    const int32_t fl = fdiv(leave - 1, 2) + 1;
    return fdiv(fdiv(fl - 1, 2) + 1 - 1, 2) + 1 + (n / 100) * 13;
}

std::string trim_ascii_ws(const std::string& s) {
    const size_t b = s.find_first_not_of(" \t\r\n");
    if (b == std::string::npos) {
        return {};
    }
    const size_t e = s.find_last_not_of(" \t\r\n");
    return s.substr(b, e - b + 1);
}

std::string normalize_qwen3_asr_language(const std::string& raw_lang) {
    std::string lang = trim_ascii_ws(raw_lang);
    const std::string prefix = "language ";
    if (lang.size() >= prefix.size()) {
        std::string head = lang.substr(0, prefix.size());
        std::transform(head.begin(), head.end(), head.begin(), [](unsigned char c) {
            return static_cast<char>(std::tolower(c));
        });
        if (head == prefix) {
            lang = trim_ascii_ws(lang.substr(prefix.size()));
        }
    }
    std::string low = lang;
    std::transform(low.begin(), low.end(), low.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
    });
    if (low.empty() || low == "none" || low == "null" || low == "unknown") {
        return {};
    }
    if (low == "chinese" || low == "mandarin" || low == "zh") {
        return "zh";
    }
    if (low == "english" || low == "en") {
        return "en";
    }
    if (low == "cantonese" || low == "yue") {
        return "yue";
    }
    if (low == "japanese" || low == "ja") {
        return "ja";
    }
    if (low == "korean" || low == "ko") {
        return "ko";
    }
    return low;
}

void configure_fp32_net(ncnn::Net& net, int32_t num_threads) noexcept {
    net.opt.lightmode = true;
    net.opt.num_threads = num_threads;
    net.opt.use_vulkan_compute = false;
    net.opt.use_fp16_packed = false;
    net.opt.use_fp16_storage = false;
    net.opt.use_fp16_arithmetic = false;
    // Tencent/ncnn 20261020 src/layer/x86/gemm_x86.cpp:3537 leaves support_bf16_storage=true on
    // weight_block_quantize (18=801) layers, feeding 16-bit BF16 blobs into FP32 forward_wq_int8.
    net.opt.use_bf16_storage = false;
}

}

struct vf_qwen3_asr_handle {
    ncnn::Net mel_net;
    ncnn::Net audio_conv_net;
    ncnn::Net audio_encoder_net;
    ncnn::Net text_decoder_net;
    MappedEmbedLmHead embed_lm_head;
    QwenBbpeTokenizer tokenizer;

    int32_t attn_cnt = 28;
    int32_t hidden_size = 1024;
    int32_t head_dim = 128;
    int32_t rope_head_dim = 128;
    float rope_theta = 1000000.0f;
    int32_t vocab_size = 151936;

    int32_t audio_pad_id = 151676;
    int32_t audio_start_id = 151669;
    int32_t audio_end_id = 151670;
    int32_t asr_text_id = 151704;
    int32_t special_id_begin = 151643;

    int32_t sample_rate = 16000;
    int32_t n_fft = 400;
    int32_t hop_length = 160;
    int32_t n_mels = 128;
    int32_t chunk_frames = 100;
    int32_t tokens_per_chunk = 13;

    std::vector<int32_t> default_prefix_ids;
    std::vector<int32_t> biased_prefix_ids;
    std::vector<int32_t> default_suffix_ids;
    std::vector<int32_t> active_suffix_ids;
    std::string forced_lang_code;
    std::vector<float> inv_freq;

    std::string last_text;
    std::string last_lang;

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

    bool wav_to_logmel(const float* pcm, int32_t n, ncnn::Mat& out_logmel) const {
        if (n < hop_length || hop_length <= 0 || n_mels <= 0) {
            out_logmel.release();
            return true;
        }
        ncnn::Mat audio(n);
        std::memcpy(audio.data, pcm, static_cast<size_t>(n) * sizeof(float));

        ncnn::Mat mel;
        {
            ncnn::Extractor ex = mel_net.create_extractor();
            if (ex.input("in0", audio) != 0 || ex.extract("out0", mel) != 0 || mel.empty()) {
                return false;
            }
        }

        int32_t frames = n / hop_length;
        if (frames > mel.w) {
            frames = mel.w;
        }
        if (frames <= 0) {
            out_logmel.release();
            return true;
        }

        out_logmel.create(frames, n_mels);
        float gmax = -1.0e30f;
        for (int32_t i = 0; i < n_mels; ++i) {
            const float* src = mel.row(i);
            float* dst = out_logmel.row(i);
            for (int32_t j = 0; j < frames; ++j) {
                float v = src[j];
                if (v < 1.0e-10f) {
                    v = 1.0e-10f;
                }
                v = std::log10(v);
                dst[j] = v;
                if (v > gmax) {
                    gmax = v;
                }
            }
        }
        const float floor_v = gmax - 8.0f;
        for (int32_t i = 0; i < n_mels; ++i) {
            float* dst = out_logmel.row(i);
            for (int32_t j = 0; j < frames; ++j) {
                float v = dst[j];
                if (v < floor_v) {
                    v = floor_v;
                }
                dst[j] = (v + 4.0f) * 0.25f;
            }
        }
        return true;
    }

    bool run_audio_encoder(const ncnn::Mat& logmel, ncnn::Mat& out_audio_emb) const {
        const int32_t frames = logmel.w;
        const int32_t total_tokens = feat_out_len(frames);
        if (frames <= 0 || total_tokens <= 0 || chunk_frames <= 0) {
            out_audio_emb.release();
            return true;
        }
        const int32_t num_chunks = (frames + chunk_frames - 1) / chunk_frames;
        std::vector<ncnn::Mat> chunks;
        chunks.reserve(static_cast<size_t>(num_chunks));
        int32_t conv_w = 0;

        for (int32_t c = 0; c < num_chunks; ++c) {
            ncnn::Mat chunk(chunk_frames, n_mels, 1);
            chunk.fill(0.0f);
            ncnn::Mat plane = chunk.channel(0);
            const int32_t start = c * chunk_frames;
            const int32_t cnt = std::min<int32_t>(chunk_frames, frames - start);
            if (cnt > 0) {
                for (int32_t i = 0; i < n_mels; ++i) {
                    std::memcpy(
                        plane.row(i),
                        logmel.row(i) + start,
                        static_cast<size_t>(cnt) * sizeof(float)
                    );
                }
            }
            ncnn::Mat conv_out;
            {
                ncnn::Extractor ex = audio_conv_net.create_extractor();
                if (ex.input("in0", chunk) != 0 || ex.extract("out0", conv_out) != 0 || conv_out.empty()) {
                    return false;
                }
            }
            conv_w = conv_out.w;
            chunks.push_back(std::move(conv_out));
        }

        if (conv_w <= 0) {
            return false;
        }

        ncnn::Mat hidden(conv_w, total_tokens);
        int32_t written = 0;
        for (const auto& t : chunks) {
            for (int32_t r = 0; r < t.h && written < total_tokens; ++r, ++written) {
                std::memcpy(
                    hidden.row(written),
                    t.row(r),
                    static_cast<size_t>(conv_w) * sizeof(float)
                );
            }
        }
        if (written < total_tokens) {
            for (; written < total_tokens; ++written) {
                std::memset(hidden.row(written), 0, static_cast<size_t>(conv_w) * sizeof(float));
            }
        }

        ncnn::Extractor ex = audio_encoder_net.create_extractor();
        if (ex.input("in0", hidden) != 0 || ex.extract("out0", out_audio_emb) != 0 || out_audio_emb.empty()) {
            return false;
        }
        return out_audio_emb.w == hidden_size && out_audio_emb.h == total_tokens;
    }

    bool run_decoder_pass(
        const ncnn::Mat& embeds,
        int32_t start_pos,
        std::vector<KvLayerPair>& kv_cache,
        ncnn::Allocator* kv_allocator,
        int32_t max_seqlen_hint,
        ncnn::Mat& out_hidden
    ) const {
        const int32_t seq_len = embeds.h;
        const bool has_past = !kv_cache.empty() && !kv_cache[0].first.empty();
        const int32_t past_len = has_past ? kv_cache[0].first.h : 0;

        ncnn::Mat cos_cache;
        ncnn::Mat sin_cache;
        make_rope_cache(seq_len, start_pos, cos_cache, sin_cache);
        ncnn::Mat mask = voxflow_qwen::make_causal_mask(past_len, seq_len);

        ncnn::Extractor ex = text_decoder_net.create_extractor();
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
        } else {
            kv_cache.resize(static_cast<size_t>(attn_cnt));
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

        return ex.extract("out0", out_hidden) == 0 && !out_hidden.empty();
    }
};

extern "C" {

int32_t vf_qwen3_asr_create(const vf_qwen3_asr_config_t* config, vf_qwen3_asr_handle_t** out_handle) {
    if (config == nullptr || out_handle == nullptr || config->model_dir == nullptr) {
        voxflow_bridge::set_last_error("vf_qwen3_asr_create received null config or model_dir");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    *out_handle = nullptr;

    try {
        const std::string dir(config->model_dir);
        JsonValue manifest;
        if (!voxflow_qwen::parse_json_file(dir + "/model.json", manifest)) {
            voxflow_bridge::set_last_error("failed to parse Qwen3-ASR model.json in " + dir);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        const JsonValue* params = manifest.get("params");
        const JsonValue* tok_cfg = manifest.get("tokenizer");
        const JsonValue* setting = manifest.get("setting");
        if (params == nullptr || params->kind != JsonValue::Kind::Object) {
            voxflow_bridge::set_last_error("Qwen3-ASR model.json missing params object in " + dir);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        auto handle = std::make_unique<vf_qwen3_asr_handle>();

        if (setting != nullptr && setting->kind == JsonValue::Kind::Object) {
            handle->attn_cnt = setting->get_i32("attn_cnt", handle->attn_cnt);
            handle->hidden_size = setting->get_i32("hidden_size", handle->hidden_size);
            handle->head_dim = setting->get_i32("head_dim", handle->head_dim);
            handle->rope_head_dim = handle->head_dim;
            handle->vocab_size = setting->get_i32("vocab_size", handle->vocab_size);
            if (const JsonValue* rope = setting->get("rope"); rope != nullptr) {
                handle->rope_head_dim = rope->get_i32("rope_head_dim", handle->head_dim);
                handle->rope_theta = rope->get_f32("rope_theta", handle->rope_theta);
            }
            handle->audio_pad_id = setting->get_i32("audio_pad_token_id", handle->audio_pad_id);
            handle->audio_start_id = setting->get_i32("audio_start_token_id", handle->audio_start_id);
            handle->audio_end_id = setting->get_i32("audio_end_token_id", handle->audio_end_id);
            handle->asr_text_id = setting->get_i32("asr_text_token_id", handle->asr_text_id);
            handle->special_id_begin = setting->get_i32("special_token_id_begin", handle->special_id_begin);

            if (const JsonValue* audio = setting->get("audio"); audio != nullptr) {
                handle->sample_rate = audio->get_i32("sampling_rate", handle->sample_rate);
                handle->n_fft = audio->get_i32("n_fft", handle->n_fft);
                handle->hop_length = audio->get_i32("hop_length", handle->hop_length);
                handle->n_mels = audio->get_i32("n_mels", handle->n_mels);
                handle->chunk_frames = audio->get_i32("chunk_frames", handle->chunk_frames);
                handle->tokens_per_chunk = audio->get_i32("tokens_per_chunk", handle->tokens_per_chunk);
            }
        }

        const std::string mel_param = dir + "/" + params->get_string("mel_param", "qwen3_asr_mel.ncnn.param");
        const std::string mel_bin = dir + "/" + params->get_string("mel_bin", "qwen3_asr_mel.ncnn.bin");
        const std::string conv_param =
            dir + "/" + params->get_string("audio_conv_param", "qwen3_asr_audio_conv.ncnn.param");
        const std::string conv_bin =
            dir + "/" + params->get_string("audio_conv_bin", "qwen3_asr_audio_conv.ncnn.bin");
        const std::string enc_param =
            dir + "/" + params->get_string("audio_encoder_param", "qwen3_asr_audio_encoder.ncnn.param");
        const std::string enc_bin =
            dir + "/" + params->get_string("audio_encoder_bin", "qwen3_asr_audio_encoder.ncnn.bin");
        const std::string embed_param =
            dir + "/" + params->get_string("text_embed_param", "qwen3_asr_text_embed.ncnn.param");
        const std::string embed_bin =
            dir + "/" + params->get_string("text_embed_bin", "qwen3_asr_text_embed.ncnn.bin");
        const std::string dec_param =
            dir + "/" + params->get_string("text_decoder_param", "qwen3_asr_decoder.ncnn.param");
        const std::string dec_bin =
            dir + "/" + params->get_string("text_decoder_bin", "qwen3_asr_decoder.ncnn.bin");

        int32_t param_hidden = 0;
        int32_t param_vocab = 0;
        if (voxflow_qwen::parse_embed_param_dims(embed_param, param_hidden, param_vocab)) {
            handle->hidden_size = param_hidden;
            handle->vocab_size = param_vocab;
        }

        std::string vocab_file = dir + "/vocab.txt";
        std::string merges_file = dir + "/merges.txt";
        std::string eos_tok = "<|im_end|>";
        std::vector<std::string> special_tokens;
        std::vector<int32_t> eos_ids;
        if (tok_cfg != nullptr && tok_cfg->kind == JsonValue::Kind::Object) {
            vocab_file = dir + "/" + tok_cfg->get_string("vocab_file", "vocab.txt");
            merges_file = dir + "/" + tok_cfg->get_string("merges_file", "merges.txt");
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

        if (!handle->tokenizer.load(
                vocab_file,
                merges_file,
                special_tokens,
                eos_tok,
                eos_ids,
                handle->special_id_begin
            )) {
            voxflow_bridge::set_last_error("failed to load Qwen3-ASR BPE tokenizer from " + dir);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        if (!handle->embed_lm_head.load(embed_bin, handle->vocab_size, handle->hidden_size)) {
            voxflow_bridge::set_last_error("failed to mmap Qwen3-ASR text_embed weights: " + embed_bin);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        const int32_t big_cores = std::max<int32_t>(1, ncnn::get_physical_big_cpu_count());
        const int32_t threads =
            (config->opt.num_threads > 0) ? config->opt.num_threads : std::min<int32_t>(big_cores, 8);

        configure_fp32_net(handle->mel_net, threads);
        configure_fp32_net(handle->audio_conv_net, threads);
        configure_fp32_net(handle->audio_encoder_net, threads);
        configure_fp32_net(handle->text_decoder_net, threads);
        voxflow_qwen::register_safe_wq_gemm_layer(handle->audio_conv_net);
        voxflow_qwen::register_safe_wq_gemm_layer(handle->audio_encoder_net);
        voxflow_qwen::register_safe_wq_gemm_layer(handle->text_decoder_net);

        if (handle->mel_net.load_param(mel_param.c_str()) != 0 ||
            handle->mel_net.load_model(mel_bin.c_str()) != 0 ||
            handle->audio_conv_net.load_param(conv_param.c_str()) != 0 ||
            handle->audio_conv_net.load_model(conv_bin.c_str()) != 0 ||
            handle->audio_encoder_net.load_param(enc_param.c_str()) != 0 ||
            handle->audio_encoder_net.load_model(enc_bin.c_str()) != 0 ||
            handle->text_decoder_net.load_param(dec_param.c_str()) != 0 ||
            handle->text_decoder_net.load_model(dec_bin.c_str()) != 0) {
            voxflow_bridge::set_last_error("failed to load one or more Qwen3-ASR ncnn nets from " + dir);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        handle->default_prefix_ids = {151644, 8948, 198, 151645, 198, 151644, 872, 198, handle->audio_start_id};
        handle->biased_prefix_ids = handle->default_prefix_ids;
        handle->default_suffix_ids = {handle->audio_end_id, 151645, 198, 151644, 77091, 198};
        handle->active_suffix_ids = handle->default_suffix_ids;
        handle->init_rope_table();

        *out_handle = handle.release();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_MODEL_LOAD;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_qwen3_asr_create");
        return VF_NCNN_ERR_MODEL_LOAD;
    }
}

void vf_qwen3_asr_destroy(vf_qwen3_asr_handle_t* handle) {
    delete handle;
}

int32_t vf_qwen3_asr_set_context_hint(
    vf_qwen3_asr_handle_t* handle,
    const char* context_utf8,
    size_t context_len,
    int32_t language_id
) {
    if (handle == nullptr || (context_len > 0 && context_utf8 == nullptr)) {
        voxflow_bridge::set_last_error("vf_qwen3_asr_set_context_hint received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        std::string ctx;
        if (context_len > 0) {
            ctx = trim_ascii_ws(std::string(context_utf8, context_len));
        }

        if (ctx.empty()) {
            handle->biased_prefix_ids = handle->default_prefix_ids;
        } else {
            std::vector<int32_t> ctx_ids = handle->tokenizer.encode(ctx);
            const size_t max_ctx_tokens = (handle->hidden_size > 1024) ? 512u : 128u;
            if (ctx_ids.size() > max_ctx_tokens) {
                ctx_ids.resize(max_ctx_tokens);
            }
            std::vector<int32_t> built;
            built.reserve(ctx_ids.size() + 10);
            built.insert(built.end(), {151644, 8948, 198});
            built.insert(built.end(), ctx_ids.begin(), ctx_ids.end());
            built.insert(built.end(), {151645, 198, 151644, 872, 198, handle->audio_start_id});
            handle->biased_prefix_ids = std::move(built);
        }

        std::string lang_prompt;
        std::string lang_code;
        switch (language_id) {
            case VF_LANG_ZH:
                lang_prompt = "language Chinese";
                lang_code = "zh";
                break;
            case VF_LANG_EN:
                lang_prompt = "language English";
                lang_code = "en";
                break;
            case VF_LANG_YUE:
                lang_prompt = "language Cantonese";
                lang_code = "yue";
                break;
            case VF_LANG_JA:
                lang_prompt = "language Japanese";
                lang_code = "ja";
                break;
            case VF_LANG_KO:
                lang_prompt = "language Korean";
                lang_code = "ko";
                break;
            default:
                break;
        }

        handle->forced_lang_code = lang_code;
        if (lang_prompt.empty()) {
            handle->active_suffix_ids = handle->default_suffix_ids;
        } else {
            std::vector<int32_t> lang_ids = handle->tokenizer.encode(lang_prompt);
            std::vector<int32_t> suffix = handle->default_suffix_ids;
            suffix.insert(suffix.end(), lang_ids.begin(), lang_ids.end());
            suffix.push_back(handle->asr_text_id);
            handle->active_suffix_ids = std::move(suffix);
        }
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INVALID_VALUE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_qwen3_asr_set_context_hint");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
}

namespace {

int32_t run_qwen3_asr_decode_impl(
    vf_qwen3_asr_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint32_t max_new_tokens,
    bool apply_context_bias,
    vf_transcript_view_t* out_view
) {
    if (handle == nullptr || out_view == nullptr || (sample_count > 0 && pcm_samples == nullptr)) {
        voxflow_bridge::set_last_error("vf_qwen3_asr_decode received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    if (sample_count > 0 && sample_rate_hz == 0) {
        voxflow_bridge::set_last_error("vf_qwen3_asr_decode received zero sample_rate_hz");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        handle->last_text.clear();
        handle->last_lang.clear();
        *out_view = vf_transcript_view_t{};
        out_view->text_utf8 = handle->last_text.c_str();
        out_view->lang_utf8 = handle->last_lang.c_str();

        if (sample_count == 0) {
            return VF_NCNN_OK;
        }

        const std::vector<float> pcm_16k = resample_pcm_linear(
            pcm_samples,
            sample_count,
            sample_rate_hz,
            static_cast<uint32_t>(handle->sample_rate)
        );
        if (static_cast<int32_t>(pcm_16k.size()) < handle->hop_length) {
            return VF_NCNN_OK;
        }

        ncnn::Mat logmel;
        if (!handle->wav_to_logmel(pcm_16k.data(), static_cast<int32_t>(pcm_16k.size()), logmel)) {
            voxflow_bridge::set_last_error("Qwen3-ASR mel spectrogram extraction failed");
            return VF_NCNN_ERR_INFERENCE;
        }
        if (logmel.empty() || logmel.w <= 0) {
            return VF_NCNN_OK;
        }

        ncnn::Mat audio_emb;
        if (!handle->run_audio_encoder(logmel, audio_emb)) {
            voxflow_bridge::set_last_error("Qwen3-ASR audio encoder pass failed");
            return VF_NCNN_ERR_INFERENCE;
        }
        if (audio_emb.empty() || audio_emb.h <= 0) {
            return VF_NCNN_OK;
        }

        const std::vector<int32_t>& prefix =
            apply_context_bias ? handle->biased_prefix_ids : handle->default_prefix_ids;
        const std::vector<int32_t>& suffix =
            apply_context_bias ? handle->active_suffix_ids : handle->default_suffix_ids;

        const int32_t audio_len = audio_emb.h;
        std::vector<int32_t> token_ids;
        token_ids.reserve(prefix.size() + static_cast<size_t>(audio_len) + suffix.size());
        token_ids.insert(token_ids.end(), prefix.begin(), prefix.end());
        const int32_t first_audio_index = static_cast<int32_t>(token_ids.size());
        token_ids.insert(token_ids.end(), static_cast<size_t>(audio_len), handle->audio_pad_id);
        token_ids.insert(token_ids.end(), suffix.begin(), suffix.end());
        const int32_t seq_len = static_cast<int32_t>(token_ids.size());

        ncnn::Mat prompt_embeds = handle->embed_lm_head.embed_tokens(token_ids.data(), token_ids.size());
        for (int32_t i = 0; i < audio_len; ++i) {
            std::memcpy(
                prompt_embeds.row(first_audio_index + i),
                audio_emb.row(i),
                static_cast<size_t>(handle->hidden_size) * sizeof(float)
            );
        }

        const uint32_t cap_tokens = (max_new_tokens > 0) ? std::min<uint32_t>(max_new_tokens, 512u) : 192u;
        const int32_t total_hint = seq_len + static_cast<int32_t>(cap_tokens) + 8;

        ncnn::UnlockedPoolAllocator kv_pool;
        kv_pool.set_size_compare_ratio(0.0f);
        std::vector<KvLayerPair> kv_cache;
        ncnn::Mat prefill_hidden;
        if (!handle->run_decoder_pass(
                prompt_embeds,
                0,
                kv_cache,
                &kv_pool,
                total_hint,
                prefill_hidden
            )) {
            voxflow_bridge::set_last_error("Qwen3-ASR text decoder prefill failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        std::vector<int32_t> generated_ids;
        generated_ids.reserve(cap_tokens);

        int32_t cur_pos = seq_len;
        int32_t cur_token = handle->embed_lm_head.argmax_next_token(
            prefill_hidden.row(seq_len - 1),
            generated_ids,
            handle->text_decoder_net.opt.num_threads
        );

        for (uint32_t step = 0; step < cap_tokens; ++step) {
            if (handle->tokenizer.is_eos(cur_token)) {
                break;
            }
            generated_ids.push_back(cur_token);
            if (step + 1 >= cap_tokens) {
                break;
            }

            const ncnn::Mat step_embed = handle->embed_lm_head.embed_tokens(&cur_token, 1);
            ncnn::Mat step_hidden;
            if (!handle->run_decoder_pass(
                    step_embed,
                    cur_pos,
                    kv_cache,
                    &kv_pool,
                    total_hint,
                    step_hidden
                )) {
                voxflow_bridge::set_last_error("Qwen3-ASR autoregressive decode step failed");
                return VF_NCNN_ERR_INFERENCE;
            }
            ++cur_pos;
            cur_token = handle->embed_lm_head.argmax_next_token(
                step_hidden.row(0),
                generated_ids,
                handle->text_decoder_net.opt.num_threads
            );
        }

        kv_cache.clear();

        auto split_it = std::find(generated_ids.begin(), generated_ids.end(), handle->asr_text_id);
        std::vector<int32_t> lang_ids;
        std::vector<int32_t> text_ids;
        if (split_it != generated_ids.end()) {
            lang_ids.assign(generated_ids.begin(), split_it);
            text_ids.assign(split_it + 1, generated_ids.end());
            handle->last_lang = normalize_qwen3_asr_language(handle->tokenizer.decode(lang_ids));
        } else {
            text_ids = std::move(generated_ids);
            if (apply_context_bias && !handle->forced_lang_code.empty()) {
                handle->last_lang = handle->forced_lang_code;
            }
        }

        handle->last_text = trim_ascii_ws(handle->tokenizer.decode(text_ids));

        out_view->text_utf8 = handle->last_text.c_str();
        out_view->text_len = handle->last_text.size();
        out_view->lang_utf8 = handle->last_lang.c_str();
        out_view->lang_len = handle->last_lang.size();
        out_view->tokens = nullptr;
        out_view->token_count = 0;
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_qwen3_asr_decode");
        return VF_NCNN_ERR_INFERENCE;
    }
}

inline float bf16_bits_to_fp32(uint16_t b) noexcept {
    const uint32_t u = static_cast<uint32_t>(b) << 16;
    float f = 0.0f;
    std::memcpy(&f, &u, sizeof(float));
    return f;
}

inline size_t align4_size(size_t n) noexcept {
    return (n + 3u) & ~static_cast<size_t>(3u);
}

struct ScopedCFile {
    std::FILE* fp = nullptr;
    ScopedCFile(const char* path, const char* mode) noexcept : fp(std::fopen(path, mode)) {}
    ~ScopedCFile() {
        if (fp != nullptr) {
            std::fclose(fp);
        }
    }
    ScopedCFile(const ScopedCFile&) = delete;
    ScopedCFile& operator=(const ScopedCFile&) = delete;
};

}

int32_t vf_qwen3_asr_decode(
    vf_qwen3_asr_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint32_t max_new_tokens,
    vf_transcript_view_t* out_view
) {
    return run_qwen3_asr_decode_impl(
        handle,
        pcm_samples,
        sample_count,
        sample_rate_hz,
        max_new_tokens,
        true,
        out_view
    );
}

int32_t vf_qwen3_asr_decode_unbiased(
    vf_qwen3_asr_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint32_t max_new_tokens,
    vf_transcript_view_t* out_view
) {
    return run_qwen3_asr_decode_impl(
        handle,
        pcm_samples,
        sample_count,
        sample_rate_hz,
        max_new_tokens,
        false,
        out_view
    );
}

int32_t vf_ncnn_quantize_bf16_decoder_to_wq801(
    const char* in_param_path,
    const char* in_bf16_bin_path,
    const char* out_param_path,
    const char* out_wq801_bin_path
) {
    if (in_param_path == nullptr || in_bf16_bin_path == nullptr ||
        out_param_path == nullptr || out_wq801_bin_path == nullptr) {
        voxflow_bridge::set_last_error("vf_ncnn_quantize_bf16_decoder_to_wq801 received null path");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        std::string err;
        if (!voxflow_wq801::quantize_bf16_decoder_to_wq801_files(
                in_param_path,
                in_bf16_bin_path,
                out_param_path,
                out_wq801_bin_path,
                &err
            )) {
            voxflow_bridge::set_last_error(err);
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_MODEL_LOAD;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_ncnn_quantize_bf16_decoder_to_wq801");
        return VF_NCNN_ERR_MODEL_LOAD;
    }
}

}
