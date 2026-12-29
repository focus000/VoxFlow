#include "bridge_internal.h"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <fstream>
#include <limits>
#include <memory>
#include <mutex>
#include <numeric>
#include <queue>
#include <sstream>
#include <string>
#include <tuple>
#include <unordered_map>
#include <utility>
#include <vector>

#include "allocator.h"
#include "cpu.h"
#include "gpu.h"
#include "kaldi-native-fbank/csrc/online-feature.h"
#include "layer.h"
#include "mat.h"
#include "net.h"

namespace {

std::vector<float> resample_to_16khz(const float* pcm, size_t count, uint32_t src_hz) {
    if (count == 0) {
        return {};
    }
    if (src_hz == 16000 || src_hz == 0) {
        return std::vector<float>(pcm, pcm + count);
    }
    const double ratio = 16000.0 / static_cast<double>(src_hz);
    const size_t out_len = std::max<size_t>(1, static_cast<size_t>(std::llround(count * ratio)));
    std::vector<float> out(out_len, 0.0f);
    for (size_t i = 0; i < out_len; ++i) {
        double src_pos = static_cast<double>(i) / ratio;
        size_t idx0 = std::min<size_t>(count - 1, static_cast<size_t>(src_pos));
        size_t idx1 = std::min<size_t>(count - 1, idx0 + 1);
        float frac = static_cast<float>(src_pos - static_cast<double>(idx0));
        out[i] = pcm[idx0] * (1.0f - frac) + pcm[idx1] * frac;
    }
    return out;
}

class SymbolTable {
public:
    bool load(const char* path) {
        if (path == nullptr) {
            return false;
        }
        std::ifstream is(path);
        if (!is.is_open()) {
            return false;
        }

        id2sym_.clear();
        sym2id_.clear();
        max_sym_bytes_ = 1;
        size_t upper_ascii = 0;
        size_t lower_ascii = 0;

        std::string line;
        while (std::getline(is, line)) {
            while (!line.empty() && (line.back() == '\r' || line.back() == '\n' ||
                                     line.back() == ' ' || line.back() == '\t')) {
                line.pop_back();
            }
            if (line.empty()) {
                continue;
            }
            size_t split_pos = line.find_last_of(" \t");
            if (split_pos == std::string::npos || split_pos == 0) {
                continue;
            }
            size_t sym_end = split_pos;
            while (sym_end > 0 && (line[sym_end - 1] == ' ' || line[sym_end - 1] == '\t')) {
                --sym_end;
            }
            std::string sym = line.substr(0, sym_end);
            std::string id_str = line.substr(split_pos + 1);
            char* endptr = nullptr;
            long parsed_id = std::strtol(id_str.c_str(), &endptr, 10);
            if (endptr == id_str.c_str()) {
                continue;
            }
            int32_t id = static_cast<int32_t>(parsed_id);

            for (size_t pos = 0; pos + 3 <= sym.size();) {
                const auto b0 = static_cast<uint8_t>(sym[pos]);
                const auto b1 = static_cast<uint8_t>(sym[pos + 1]);
                const auto b2 = static_cast<uint8_t>(sym[pos + 2]);
                if (b0 == 0xE2 && b1 == 0x96 && b2 == 0x81) {
                    sym.replace(pos, 3, " ");
                    pos += 1;
                } else {
                    pos += 1;
                }
            }

            if (!(sym.size() >= 4 && sym[0] == '<' && sym.back() == '>')) {
                for (char ch : sym) {
                    if (ch >= 'A' && ch <= 'Z') {
                        ++upper_ascii;
                    } else if (ch >= 'a' && ch <= 'z') {
                        ++lower_ascii;
                    }
                }
            }

            max_sym_bytes_ = std::max(max_sym_bytes_, sym.size());
            id2sym_[id] = sym;
            if (sym2id_.find(sym) == sym2id_.end()) {
                sym2id_[sym] = id;
            }
        }

        uppercase_ascii_only_ = (upper_ascii > 0 && lower_ascii == 0);
        return !id2sym_.empty();
    }

    const std::string* find_sym(int32_t id) const {
        auto it = id2sym_.find(id);
        return (it != id2sym_.end()) ? &it->second : nullptr;
    }

    std::vector<int32_t> encode_hotword(const std::string& raw_phrase) const {
        std::vector<int32_t> out;
        if (raw_phrase.empty()) {
            return out;
        }

        std::string normalized;
        normalized.reserve(raw_phrase.size() + 4);
        bool prev_space = true;
        for (size_t i = 0; i < raw_phrase.size(); ++i) {
            unsigned char uch = static_cast<unsigned char>(raw_phrase[i]);
            if (uch == ' ' || uch == '\t' || uch == '\r' || uch == '\n') {
                prev_space = true;
                continue;
            }
            if (uch < 0x80) {
                if (prev_space) {
                    normalized.push_back(' ');
                    prev_space = false;
                }
                char ch = static_cast<char>(uch);
                if (uppercase_ascii_only_ && ch >= 'a' && ch <= 'z') {
                    ch = static_cast<char>(ch - 'a' + 'A');
                }
                normalized.push_back(ch);
            } else {
                prev_space = false;
                normalized.push_back(static_cast<char>(uch));
            }
        }

        size_t pos = 0;
        while (pos < normalized.size()) {
            size_t best_len = 0;
            int32_t best_id = -1;
            size_t max_try = std::min(max_sym_bytes_, normalized.size() - pos);
            for (size_t len = max_try; len >= 1; --len) {
                auto it = sym2id_.find(normalized.substr(pos, len));
                if (it != sym2id_.end() && it->second != 0 && it->second != 2) {
                    best_len = len;
                    best_id = it->second;
                    break;
                }
            }

            if (best_len == 0 && normalized[pos] == ' ') {
                ++pos;
                continue;
            }
            if (best_len == 0) {
                return {};
            }
            out.push_back(best_id);
            pos += best_len;
        }
        return out;
    }

private:
    std::unordered_map<int32_t, std::string> id2sym_;
    std::unordered_map<std::string, int32_t> sym2id_;
    size_t max_sym_bytes_ = 1;
    bool uppercase_ascii_only_ = false;
};

struct TranscriptArena {
    std::string text;
    std::string lang;
    std::vector<std::string> token_texts;
    std::vector<vf_token_span_c_t> token_spans;

    void clear() {
        text.clear();
        lang.clear();
        token_texts.clear();
        token_spans.clear();
    }

    void export_view(vf_transcript_view_t* out_view) {
        token_spans.resize(token_texts.size());
        for (size_t i = 0; i < token_texts.size(); ++i) {
            token_spans[i].text_utf8 = token_texts[i].c_str();
            token_spans[i].text_len = token_texts[i].size();
        }
        out_view->text_utf8 = text.c_str();
        out_view->text_len = text.size();
        out_view->lang_utf8 = lang.c_str();
        out_view->lang_len = lang.size();
        out_view->tokens = token_spans.empty() ? nullptr : token_spans.data();
        out_view->token_count = token_spans.size();
    }
};

bool is_control_tag(const std::string& sym) {
    return sym.size() >= 5 && sym[0] == '<' && sym[1] == '|' &&
           sym[sym.size() - 2] == '|' && sym[sym.size() - 1] == '>';
}

class SinusoidalPositionEncoder {
public:
    explicit SinusoidalPositionEncoder(int32_t dim) : dim_(dim) {}

    ncnn::Mat encode(int32_t len) {
        std::lock_guard<std::mutex> lock(mutex_);
        if (pos_.h < len) {
            resize(len);
        }
        return pos_.row_range(0, len).clone();
    }

private:
    void resize(int32_t timesteps) {
        pos_.create(dim_, timesteps);
        const int32_t half_dim = dim_ / 2;
        const float log_inc = std::log(10000.0f) / static_cast<float>(half_dim - 1);
        float* out = pos_;
        for (int32_t t = 0; t < timesteps; ++t) {
            const float pos = static_cast<float>(t + 1);
            for (int32_t i = 0; i < half_dim; ++i) {
                const float inv_ts = std::exp(-static_cast<float>(i) * log_inc);
                const float angle = pos * inv_ts;
                out[t * dim_ + i] = std::sin(angle);
                out[t * dim_ + i + half_dim] = std::cos(angle);
            }
        }
    }

    std::mutex mutex_;
    int32_t dim_;
    ncnn::Mat pos_;
};

class SherpaMetaDataLayer : public ncnn::Layer {
public:
    int load_param(const ncnn::ParamDict& pd) override {
        arg0 = pd.get(0, 0);
        arg1 = pd.get(1, 0);
        arg2 = pd.get(2, 0);
        arg3 = pd.get(3, 0);
        arg4 = pd.get(4, 0);
        arg5 = pd.get(5, 0);
        arg6 = pd.get(6, 0);
        arg7 = pd.get(7, 0);
        arg8 = pd.get(8, 0);
        arg9 = pd.get(9, 0);
        arg10 = pd.get(10, 0);
        arg11 = pd.get(11, 0);
        arg12 = pd.get(12, 0);
        arg13 = pd.get(13, 0);
        arg14 = pd.get(14, 0);
        arg15 = pd.get(15, 0);

        arg16 = pd.get(16, ncnn::Mat());
        arg17 = pd.get(17, ncnn::Mat());
        arg18 = pd.get(18, ncnn::Mat());
        arg19 = pd.get(19, ncnn::Mat());
        arg20 = pd.get(20, ncnn::Mat());
        arg21 = pd.get(21, ncnn::Mat());
        arg22 = pd.get(22, ncnn::Mat());
        arg23 = pd.get(23, ncnn::Mat());

        arg24 = pd.get(24, 0.0f);
        arg25 = pd.get(25, 0.0f);
        arg26 = pd.get(26, 0.0f);
        arg27 = pd.get(27, 0.0f);
        arg28 = pd.get(28, 0.0f);
        arg29 = pd.get(29, 0.0f);
        arg30 = pd.get(30, 0.0f);
        arg31 = pd.get(31, 0.0f);
        return 0;
    }

    int32_t arg0 = 0, arg1 = 0, arg2 = 0, arg3 = 0, arg4 = 0, arg5 = 0, arg6 = 0, arg7 = 0;
    int32_t arg8 = 0, arg9 = 0, arg10 = 0, arg11 = 0, arg12 = 0, arg13 = 0, arg14 = 0, arg15 = 0;
    ncnn::Mat arg16, arg17, arg18, arg19, arg20, arg21, arg22, arg23;
    float arg24 = 0, arg25 = 0, arg26 = 0, arg27 = 0, arg28 = 0, arg29 = 0, arg30 = 0, arg31 = 0;
};

class PoolingModuleNoProjLayer : public ncnn::Layer {
public:
    PoolingModuleNoProjLayer() {
        one_blob_only = false;
        support_inplace = false;
    }

    int forward(
        const std::vector<ncnn::Mat>& bottom_blobs,
        std::vector<ncnn::Mat>& top_blobs,
        const ncnn::Option& opt
    ) const override {
        const ncnn::Mat& x = bottom_blobs[0];
        const ncnn::Mat& cached_len = bottom_blobs[1];
        const ncnn::Mat& cached_avg = bottom_blobs[2];

        ncnn::Mat& out_x = top_blobs[0];
        out_x.create_like(x, opt.blob_allocator);
        ncnn::Mat& out_cached_len = top_blobs[1];
        out_cached_len.create(cached_len.w, cached_len.elemsize, opt.blob_allocator);
        ncnn::Mat& out_cached_avg = top_blobs[2];
        out_cached_avg.create_like(cached_avg, opt.blob_allocator);
        if (out_x.empty() || out_cached_len.empty() || out_cached_avg.empty()) {
            return -100;
        }

        const int32_t w = x.w;
        const int32_t h = x.h;
        const float* x_ptr = x;
        const float* avg_ptr = cached_avg;
        float* out_ptr = out_x;
        const float n = cached_len[0];

        for (int32_t c = 0; c < w; ++c) {
            out_ptr[c] = x_ptr[c] + n * avg_ptr[c];
        }
        for (int32_t r = 1; r < h; ++r) {
            const float* x_cur = x.row(r);
            float* out_prev = out_x.row(r - 1);
            float* out_cur = out_x.row(r);
            const float scale = 1.0f / (n + static_cast<float>(r));
            for (int32_t c = 0; c < w; ++c) {
                out_cur[c] = out_prev[c] + x_cur[c];
                out_prev[c] *= scale;
            }
        }

        float* last_row = out_x.row(h - 1);
        const float last_scale = 1.0f / (n + static_cast<float>(h));
        float* out_avg_ptr = out_cached_avg;
        for (int32_t c = 0; c < w; ++c) {
            last_row[c] *= last_scale;
            out_avg_ptr[c] = last_row[c];
        }
        out_cached_len[0] = n + static_cast<float>(h);
        return 0;
    }
};

class TensorAsStridedLayer : public ncnn::Layer {
public:
    TensorAsStridedLayer() {
        one_blob_only = true;
        support_inplace = false;
    }

    int load_param(const ncnn::ParamDict& pd) override {
        sizes_ = pd.get(0, ncnn::Mat());
        strides_ = pd.get(1, ncnn::Mat());
        storage_offset_ = pd.get(2, 0);
        if ((sizes_.dims != 1 && strides_.dims != 1 && sizes_.dims != 0) || sizes_.w != strides_.w) {
            return -100;
        }
        return 0;
    }

    int forward(const ncnn::Mat& bottom_blob, ncnn::Mat& top_blob, const ncnn::Option& opt)
        const override {
        if (sizes_.w != 3 || bottom_blob.dims != 3) {
            return -100;
        }
        const int32_t* p_sizes = sizes_;
        const int32_t* p_strides = strides_;
        const int32_t outc = p_sizes[0];
        const int32_t outh = p_sizes[1];
        const int32_t outw = p_sizes[2];
        if (bottom_blob.c != outc || p_strides[0] != bottom_blob.h * bottom_blob.w) {
            return -100;
        }

        top_blob.create(outw, outh, outc, bottom_blob.elemsize, opt.blob_allocator);
        if (top_blob.empty()) {
            return -100;
        }
        const int32_t stride1 = p_strides[1];
        const int32_t stride2 = p_strides[2];

        for (int32_t q = 0; q < outc; ++q) {
            ncnn::Mat out_m = top_blob.channel(q);
            const float* in_m = static_cast<const float*>(bottom_blob.channel(q)) + storage_offset_;
            for (int32_t y = 0; y < outh; ++y) {
                float* out_ptr = out_m.row(y);
                const float* in_ptr = in_m + y * stride1;
                for (int32_t x = 0; x < outw; ++x) {
                    out_ptr[x] = in_ptr[x * stride2];
                }
            }
        }
        return 0;
    }

private:
    ncnn::Mat sizes_;
    ncnn::Mat strides_;
    int32_t storage_offset_ = 0;
};

class SimpleUpsampleLayer : public ncnn::Layer {
public:
    SimpleUpsampleLayer() {
        one_blob_only = true;
        support_inplace = false;
    }

    int load_param(const ncnn::ParamDict& pd) override {
        upsample_ = pd.get(0, 0);
        num_channels_ = pd.get(1, 0);
        int32_t bias_data_size = pd.get(2, 0);
        return (bias_data_size == upsample_ * num_channels_) ? 0 : -100;
    }

    int load_model(const ncnn::ModelBin& mb) override {
        bias_ = mb.load(num_channels_, upsample_, 0);
        return bias_.empty() ? -100 : 0;
    }

    int forward(const ncnn::Mat& bottom_blob, ncnn::Mat& top_blob, const ncnn::Option& opt)
        const override {
        const int32_t outw = bottom_blob.w;
        const int32_t outh = upsample_;
        const int32_t outc = bottom_blob.h;
        top_blob.create(outw, outh, outc, bottom_blob.elemsize, opt.blob_allocator);
        if (top_blob.empty()) {
            return -100;
        }
        for (int32_t q = 0; q < outc; ++q) {
            ncnn::Mat out_m = top_blob.channel(q);
            const float* a_ptr = bottom_blob.row(q);
            for (int32_t y = 0; y < outh; ++y) {
                float* out_ptr = out_m.row(y);
                const float* b_ptr = bias_.row(y);
                for (int32_t x = 0; x < outw; ++x) {
                    out_ptr[x] = a_ptr[x] + b_ptr[x];
                }
            }
        }
        top_blob = top_blob.reshape(outw, outh * outc);
        return 0;
    }

private:
    int32_t upsample_ = 0;
    int32_t num_channels_ = 0;
    ncnn::Mat bias_;
};

class StackLayer : public ncnn::Layer {
public:
    StackLayer() {
        one_blob_only = false;
        support_inplace = false;
    }

    int load_param(const ncnn::ParamDict& pd) override {
        axis_ = pd.get(0, 0);
        return (axis_ == 0) ? 0 : -100;
    }

    int forward(
        const std::vector<ncnn::Mat>& bottom_blobs,
        std::vector<ncnn::Mat>& top_blobs,
        const ncnn::Option& opt
    ) const override {
        if (bottom_blobs.empty()) {
            return -100;
        }
        const int32_t dims = bottom_blobs[0].dims;
        const size_t elemsize = bottom_blobs[0].elemsize;
        if (dims == 1) {
            const int32_t out_w = bottom_blobs[0].w;
            const int32_t out_h = static_cast<int32_t>(bottom_blobs.size());
            ncnn::Mat& top = top_blobs[0];
            top.create(out_w, out_h, elemsize, opt.blob_allocator);
            if (top.empty()) {
                return -100;
            }
            auto* outptr = static_cast<unsigned char*>(top.data);
            const size_t bytes_per_blob = static_cast<size_t>(out_w) * elemsize;
            for (const auto& b : bottom_blobs) {
                std::memcpy(outptr, b.data, bytes_per_blob);
                outptr += bytes_per_blob;
            }
            return 0;
        }
        if (dims == 2) {
            const int32_t out_w = bottom_blobs[0].w;
            const int32_t out_h = bottom_blobs[0].h;
            const int32_t out_c = static_cast<int32_t>(bottom_blobs.size());
            ncnn::Mat& top = top_blobs[0];
            top.create(out_w, out_h, out_c, elemsize, opt.blob_allocator);
            if (top.empty()) {
                return -100;
            }
            const size_t bytes_per_blob = static_cast<size_t>(out_w) * static_cast<size_t>(out_h) * elemsize;
            for (int32_t i = 0; i < out_c; ++i) {
                std::memcpy(top.channel(i).data, bottom_blobs[static_cast<size_t>(i)].data, bytes_per_blob);
            }
            return 0;
        }
        return -100;
    }

private:
    int32_t axis_ = 0;
};

ncnn::Layer* create_meta_layer(void*) { return new SherpaMetaDataLayer(); }
ncnn::Layer* create_pool_layer(void*) { return new PoolingModuleNoProjLayer(); }
ncnn::Layer* create_strided_layer(void*) { return new TensorAsStridedLayer(); }
ncnn::Layer* create_upsample_layer(void*) { return new SimpleUpsampleLayer(); }
ncnn::Layer* create_stack_layer(void*) { return new StackLayer(); }

void register_zipformer_custom_layers(ncnn::Net& net) {
    net.register_custom_layer("SherpaMetaData", create_meta_layer);
    net.register_custom_layer("PoolingModuleNoProj", create_pool_layer);
    net.register_custom_layer("TensorAsStrided", create_strided_layer);
    net.register_custom_layer("SimpleUpsample", create_upsample_layer);
    net.register_custom_layer("Stack", create_stack_layer);
}

struct ContextState {
    int32_t token = -1;
    float token_score = 0.0f;
    float node_score = 0.0f;
    float output_score = 0.0f;
    bool is_end = false;
    std::unordered_map<int32_t, std::unique_ptr<ContextState>> next;
    const ContextState* fail = nullptr;
    const ContextState* output = nullptr;

    ContextState() = default;
    ContextState(int32_t tok, float t_score, float n_score, float o_score, bool end_flag)
        : token(tok),
          token_score(t_score),
          node_score(n_score),
          output_score(o_score),
          is_end(end_flag) {}
};

class ContextGraph {
public:
    ContextGraph(const std::vector<std::vector<int32_t>>& phrases, const std::vector<float>& scores)
        : root_(std::make_unique<ContextState>()) {
        root_->fail = root_.get();
        for (size_t i = 0; i < phrases.size(); ++i) {
            if (phrases[i].empty()) {
                continue;
            }
            const float score = (i < scores.size() && scores[i] > 0.0f) ? scores[i] : 2.0f;
            ContextState* node = root_.get();
            for (size_t j = 0; j < phrases[i].size(); ++j) {
                const int32_t tok = phrases[i][j];
                const bool end_here = (j + 1 == phrases[i].size());
                auto it = node->next.find(tok);
                if (it == node->next.end()) {
                    const float n_score = node->node_score + score;
                    node->next[tok] = std::make_unique<ContextState>(
                        tok, score, n_score, end_here ? n_score : 0.0f, end_here
                    );
                } else {
                    ContextState* child = it->second.get();
                    child->token_score = std::max(score, child->token_score);
                    child->node_score = node->node_score + child->token_score;
                    child->is_end = child->is_end || end_here;
                    child->output_score = child->is_end ? child->node_score : 0.0f;
                }
                node = node->next[tok].get();
            }
        }

        std::queue<ContextState*> q;
        for (auto& kv : root_->next) {
            kv.second->fail = root_.get();
            q.push(kv.second.get());
        }
        while (!q.empty()) {
            ContextState* cur = q.front();
            q.pop();
            for (auto& kv : cur->next) {
                const ContextState* fail = cur->fail;
                while (fail->token != -1 && fail->next.find(kv.first) == fail->next.end()) {
                    fail = fail->fail;
                }
                auto fit = fail->next.find(kv.first);
                if (fit != fail->next.end()) {
                    fail = fit->second.get();
                }
                kv.second->fail = fail;

                const ContextState* out = fail;
                while (out != nullptr && !out->is_end) {
                    if (out->token == -1) {
                        out = nullptr;
                        break;
                    }
                    out = out->fail;
                }
                kv.second->output = out;
                if (out != nullptr) {
                    kv.second->output_score += out->output_score;
                }
                q.push(kv.second.get());
            }
        }
    }

    const ContextState* root() const { return root_.get(); }

    std::pair<float, const ContextState*> forward_one_step(const ContextState* state, int32_t token)
        const {
        if (state == nullptr) {
            state = root_.get();
        }
        const ContextState* node = nullptr;
        float score = 0.0f;
        auto it = state->next.find(token);
        if (it != state->next.end()) {
            node = it->second.get();
            score = node->token_score;
        } else {
            node = state->fail;
            while (node->token != -1 && node->next.find(token) == node->next.end()) {
                node = node->fail;
            }
            auto nit = node->next.find(token);
            if (nit != node->next.end()) {
                node = nit->second.get();
            }
            score = node->node_score - state->node_score;
        }

        if (node->output_score != 0.0f) {
            const float out_score = node->is_end
                                        ? node->node_score
                                        : ((node->output != nullptr) ? node->output->node_score
                                                                     : node->node_score);
            return {score + out_score - node->node_score, root_.get()};
        }
        return {score + node->output_score, node};
    }

    std::pair<float, const ContextState*> finalize(const ContextState* state) const {
        if (state == nullptr) {
            return {0.0f, root_.get()};
        }
        return {-state->node_score, root_.get()};
    }

private:
    std::unique_ptr<ContextState> root_;
};

void log_softmax_row(float* row, int32_t len) {
    if (len <= 0) {
        return;
    }
    float max_val = *std::max_element(row, row + len);
    double sum = 0.0;
    for (int32_t i = 0; i < len; ++i) {
        sum += std::exp(static_cast<double>(row[i] - max_val));
    }
    const float log_denom = max_val + static_cast<float>(std::log(sum));
    for (int32_t i = 0; i < len; ++i) {
        row[i] -= log_denom;
    }
}

double log_add_double(double a, double b) {
    if (a == -std::numeric_limits<double>::infinity()) {
        return b;
    }
    if (b == -std::numeric_limits<double>::infinity()) {
        return a;
    }
    if (a < b) {
        std::swap(a, b);
    }
    return a + std::log1p(std::exp(b - a));
}

struct BeamHyp {
    std::vector<int32_t> ys;
    std::vector<int32_t> timestamps;
    std::vector<float> token_probs;
    double log_prob = 0.0;
    const ContextState* context_state = nullptr;

    std::string key() const {
        std::string k;
        k.reserve(ys.size() * 4);
        for (int32_t id : ys) {
            k.append(reinterpret_cast<const char*>(&id), sizeof(int32_t));
        }
        return k;
    }
};

bool parse_prefixed_index(const std::string& name, const char* prefix, int32_t* out_idx) {
    const size_t plen = std::strlen(prefix);
    if (name.size() <= plen || name.compare(0, plen, prefix) != 0) {
        return false;
    }
    for (size_t i = plen; i < name.size(); ++i) {
        if (name[i] < '0' || name[i] > '9') {
            return false;
        }
    }
    *out_idx = std::atoi(name.c_str() + plen);
    return true;
}

knf::FbankOptions make_sensevoice_fbank_opts() {
    knf::FbankOptions opts;
    opts.frame_opts.dither = 0.0f;
    opts.frame_opts.snip_edges = true;
    opts.frame_opts.samp_freq = 16000.0f;
    opts.frame_opts.frame_shift_ms = 10.0f;
    opts.frame_opts.frame_length_ms = 25.0f;
    opts.frame_opts.remove_dc_offset = true;
    opts.frame_opts.window_type = "hamming";
    opts.mel_opts.num_bins = 80;
    opts.mel_opts.low_freq = 20.0f;
    opts.mel_opts.high_freq = 0.0f;
    opts.mel_opts.is_librosa = false;
    return opts;
}

knf::FbankOptions make_zipformer_fbank_opts() {
    knf::FbankOptions opts;
    opts.frame_opts.dither = 0.0f;
    opts.frame_opts.snip_edges = false;
    opts.frame_opts.samp_freq = 16000.0f;
    opts.frame_opts.frame_shift_ms = 10.0f;
    opts.frame_opts.frame_length_ms = 25.0f;
    opts.frame_opts.remove_dc_offset = true;
    opts.frame_opts.window_type = "povey";
    opts.mel_opts.num_bins = 80;
    opts.mel_opts.low_freq = 20.0f;
    opts.mel_opts.high_freq = -400.0f;
    opts.mel_opts.is_librosa = false;
    return opts;
}

}

struct vf_sensevoice_handle {
    ncnn::UnlockedPoolAllocator blob_pool;
    ncnn::UnlockedPoolAllocator workspace_pool;
    ncnn::Net net;
    SymbolTable symbols;
    SinusoidalPositionEncoder pos_encoder{560};
    knf::FbankOptions fbank_opts{make_sensevoice_fbank_opts()};
    knf::FbankComputer fbank_computer{fbank_opts};
    knf::FeatureWindowFunction fbank_window{fbank_opts.frame_opts};
    std::vector<float> pcm_scratch;
    std::vector<float> window_scratch;
    std::vector<float> raw_fbank_scratch;
    TranscriptArena arena;
};

struct ZipformerStreamState {
    std::unique_ptr<knf::OnlineFbank> fbank;
    int32_t num_processed_frames = 0;
    int32_t frame_offset = 0;
    std::vector<ncnn::Mat> encoder_states;
    std::unordered_map<std::string, BeamHyp> hyps;
    ncnn::Mat greedy_decoder_out;
    std::vector<int32_t> greedy_tokens;
    std::vector<int32_t> greedy_timestamps;
    std::vector<float> greedy_probs;
};

struct vf_zipformer_handle {
    ncnn::UnlockedPoolAllocator blob_pool;
    ncnn::UnlockedPoolAllocator workspace_pool;
    ncnn::Net encoder;
    ncnn::Net decoder;
    ncnn::Net joiner;
    SymbolTable symbols;

    int32_t decode_chunk_length = 32;
    int32_t num_left_chunks = 4;
    int32_t pad_length = 7;
    int32_t context_size = 2;
    int32_t num_active_paths = 4;

    std::vector<int32_t> num_encoder_layers;
    std::vector<int32_t> encoder_dims;
    std::vector<int32_t> attention_dims;
    std::vector<int32_t> downsampling_factors;
    std::vector<int32_t> cnn_module_kernels;

    std::vector<int32_t> encoder_in_idx;
    std::vector<int32_t> encoder_out_idx;
    int32_t decoder_in_idx = -1;
    int32_t decoder_out_idx = -1;
    int32_t joiner_enc_idx = -1;
    int32_t joiner_dec_idx = -1;
    int32_t joiner_out_idx = -1;

    std::unique_ptr<ContextGraph> context_graph;
    ZipformerStreamState live;
    TranscriptArena arena;

    int32_t segment_frames() const { return decode_chunk_length + pad_length; }
    int32_t offset_frames() const { return decode_chunk_length; }

    std::vector<ncnn::Mat> make_init_encoder_states() const {
        const size_t n_stages = num_encoder_layers.size();
        std::vector<ncnn::Mat> len_v, avg_v, key_v, val_v, val2_v, conv1_v, conv2_v;
        len_v.reserve(n_stages);
        avg_v.reserve(n_stages);
        key_v.reserve(n_stages);
        val_v.reserve(n_stages);
        val2_v.reserve(n_stages);
        conv1_v.reserve(n_stages);
        conv2_v.reserve(n_stages);

        const int32_t left_ctx_base = (decode_chunk_length / 2) * num_left_chunks;
        for (size_t i = 0; i < n_stages; ++i) {
            const int32_t nl = num_encoder_layers[i];
            const int32_t ds = downsampling_factors[i];
            const int32_t ad = attention_dims[i];
            const int32_t lc = left_ctx_base / ds;
            const int32_t ed = encoder_dims[i];
            const int32_t ck = cnn_module_kernels[i];

            ncnn::Mat c_len(nl);
            ncnn::Mat c_avg(ed, nl);
            ncnn::Mat c_key(ad, lc, nl);
            ncnn::Mat c_val(ad / 2, lc, nl);
            ncnn::Mat c_val2(ad / 2, lc, nl);
            ncnn::Mat c_conv1(ck - 1, ed, nl);
            ncnn::Mat c_conv2(ck - 1, ed, nl);

            c_len.fill(0.0f);
            c_avg.fill(0.0f);
            c_key.fill(0.0f);
            c_val.fill(0.0f);
            c_val2.fill(0.0f);
            c_conv1.fill(0.0f);
            c_conv2.fill(0.0f);

            len_v.push_back(c_len);
            avg_v.push_back(c_avg);
            key_v.push_back(c_key);
            val_v.push_back(c_val);
            val2_v.push_back(c_val2);
            conv1_v.push_back(c_conv1);
            conv2_v.push_back(c_conv2);
        }

        std::vector<ncnn::Mat> states;
        states.reserve(n_stages * 7);
        states.insert(states.end(), len_v.begin(), len_v.end());
        states.insert(states.end(), avg_v.begin(), avg_v.end());
        states.insert(states.end(), key_v.begin(), key_v.end());
        states.insert(states.end(), val_v.begin(), val_v.end());
        states.insert(states.end(), val2_v.begin(), val2_v.end());
        states.insert(states.end(), conv1_v.begin(), conv1_v.end());
        states.insert(states.end(), conv2_v.begin(), conv2_v.end());
        return states;
    }

    void reset_stream_state(ZipformerStreamState& st, const ContextGraph* cg) const {
        st.fbank = std::make_unique<knf::OnlineFbank>(make_zipformer_fbank_opts());
        st.num_processed_frames = 0;
        st.frame_offset = 0;
        st.encoder_states = make_init_encoder_states();
        st.greedy_decoder_out.release();
        st.greedy_tokens.assign(static_cast<size_t>(context_size), 0);
        st.greedy_timestamps.clear();
        st.greedy_probs.clear();

        st.hyps.clear();
        BeamHyp init_hyp;
        init_hyp.ys.assign(static_cast<size_t>(context_size), 0);
        init_hyp.log_prob = 0.0;
        init_hyp.context_state = (cg != nullptr) ? cg->root() : nullptr;
        st.hyps.emplace(init_hyp.key(), std::move(init_hyp));
    }

    ncnn::Mat run_decoder_1d(const int32_t* ctx_tokens) {
        ncnn::Mat dec_in(context_size);
        int32_t* p = dec_in;
        for (int32_t i = 0; i < context_size; ++i) {
            p[i] = ctx_tokens[i];
        }
        ncnn::Extractor ex = decoder.create_extractor();
        ex.input(decoder_in_idx, dec_in);
        ncnn::Mat dec_out;
        ex.extract(decoder_out_idx, dec_out);
        return dec_out.reshape(dec_out.w);
    }

    ncnn::Mat run_joiner(const ncnn::Mat& enc_out, const ncnn::Mat& dec_out) {
        ncnn::Extractor ex = joiner.create_extractor();
        ex.input(joiner_enc_idx, enc_out);
        ex.input(joiner_dec_idx, dec_out);
        ncnn::Mat out;
        ex.extract(joiner_out_idx, out);
        return out;
    }

    bool run_encoder_step(const ncnn::Mat& features, std::vector<ncnn::Mat>& states, ncnn::Mat& out) {
        ncnn::Extractor ex = encoder.create_extractor();
        if (ex.input(encoder_in_idx[0], features) != 0) {
            return false;
        }
        for (size_t i = 1; i < encoder_in_idx.size(); ++i) {
            if (ex.input(encoder_in_idx[i], states[i - 1]) != 0) {
                return false;
            }
        }
        if (ex.extract(encoder_out_idx[0], out) != 0 || out.empty()) {
            return false;
        }

        const size_t n_stages = num_encoder_layers.size();
        std::vector<ncnn::Mat> next_states(n_stages * 7);
        for (size_t i = 1; i < encoder_out_idx.size(); ++i) {
            if (ex.extract(encoder_out_idx[i], next_states[i - 1]) != 0) {
                return false;
            }
        }
        for (size_t i = 0; i < n_stages; ++i) {
            next_states[i] = next_states[i].reshape(next_states[i].h);
        }
        for (size_t i = n_stages; i < n_stages * 2; ++i) {
            next_states[i] = next_states[i].reshape(next_states[i].w, next_states[i].c);
        }
        states = std::move(next_states);
        return true;
    }

    void decode_greedy_chunk(const ncnn::Mat& encoder_out, ZipformerStreamState& st) {
        if (st.greedy_decoder_out.empty()) {
            const int32_t* tail =
                st.greedy_tokens.data() + (st.greedy_tokens.size() - static_cast<size_t>(context_size));
            st.greedy_decoder_out = run_decoder_1d(tail);
        }

        for (int32_t t = 0; t < encoder_out.h; ++t) {
            ncnn::Mat enc_t(encoder_out.w, const_cast<float*>(encoder_out.row(t)));
            ncnn::Mat joiner_out = run_joiner(enc_t, st.greedy_decoder_out);
            const float* logits = joiner_out.row(0);
            const int32_t vocab = joiner_out.w;
            const float* max_it = std::max_element(logits, logits + vocab);
            const int32_t best_id = static_cast<int32_t>(std::distance(logits, max_it));

            if (best_id != 0 && best_id != 2) {
                const float max_val = *max_it;
                double sum_exp = 0.0;
                for (int32_t v = 0; v < vocab; ++v) {
                    sum_exp += std::exp(static_cast<double>(logits[v] - max_val));
                }
                const float prob = static_cast<float>(1.0 / sum_exp);

                st.greedy_tokens.push_back(best_id);
                st.greedy_timestamps.push_back(st.frame_offset + t);
                st.greedy_probs.push_back(prob);

                const int32_t* tail = st.greedy_tokens.data() +
                                      (st.greedy_tokens.size() - static_cast<size_t>(context_size));
                st.greedy_decoder_out = run_decoder_1d(tail);
            }
        }
        st.frame_offset += encoder_out.h;
    }

    void decode_beam_chunk(
        const ncnn::Mat& encoder_out,
        ZipformerStreamState& st,
        const ContextGraph* cg
    ) {
        const int32_t beam = std::max<int32_t>(1, num_active_paths);
        for (int32_t t = 0; t < encoder_out.h; ++t) {
            std::vector<BeamHyp> prev;
            prev.reserve(st.hyps.size());
            for (auto& kv : st.hyps) {
                prev.push_back(std::move(kv.second));
            }
            st.hyps.clear();

            const int32_t k = std::min<int32_t>(beam, static_cast<int32_t>(prev.size()));
            std::partial_sort(
                prev.begin(),
                prev.begin() + k,
                prev.end(),
                [](const BeamHyp& a, const BeamHyp& b) {
                    return (a.log_prob / static_cast<double>(a.ys.size())) >
                           (b.log_prob / static_cast<double>(b.ys.size()));
                }
            );
            prev.resize(static_cast<size_t>(k));

            ncnn::Mat dec_out_2d;
            for (int32_t i = 0; i < k; ++i) {
                const auto& ys = prev[static_cast<size_t>(i)].ys;
                const int32_t* tail = ys.data() + (ys.size() - static_cast<size_t>(context_size));
                ncnn::Mat d1 = run_decoder_1d(tail);
                if (i == 0) {
                    dec_out_2d.create(d1.w, k);
                }
                std::memcpy(dec_out_2d.row(i), static_cast<const float*>(d1), d1.w * sizeof(float));
            }

            ncnn::Mat enc_t(encoder_out.w, 1, const_cast<float*>(encoder_out.row(t)));
            ncnn::Mat joiner_out = run_joiner(enc_t, dec_out_2d);
            const int32_t vocab = joiner_out.w;
            for (int32_t i = 0; i < joiner_out.h; ++i) {
                log_softmax_row(joiner_out.row(i), vocab);
            }

            std::vector<float> combined(static_cast<size_t>(k * vocab));
            for (int32_t i = 0; i < k; ++i) {
                const float* row = joiner_out.row(i);
                const float base_lp = static_cast<float>(prev[static_cast<size_t>(i)].log_prob);
                float* dst = combined.data() + static_cast<size_t>(i * vocab);
                for (int32_t v = 0; v < vocab; ++v) {
                    dst[v] = row[v] + base_lp;
                }
            }

            const int32_t total_candidates = k * vocab;
            const int32_t top_n = std::min<int32_t>(beam, total_candidates);
            std::vector<int32_t> indices(static_cast<size_t>(total_candidates));
            std::iota(indices.begin(), indices.end(), 0);
            std::partial_sort(
                indices.begin(),
                indices.begin() + top_n,
                indices.end(),
                [&combined](int32_t a, int32_t b) {
                    return combined[static_cast<size_t>(a)] > combined[static_cast<size_t>(b)];
                }
            );

            for (int32_t r = 0; r < top_n; ++r) {
                const int32_t flat = indices[static_cast<size_t>(r)];
                const int32_t hyp_idx = flat / vocab;
                const int32_t tok_id = flat % vocab;
                const float token_lp = joiner_out.row(hyp_idx)[tok_id];

                BeamHyp next_hyp = prev[static_cast<size_t>(hyp_idx)];
                float ctx_bonus = 0.0f;
                if (tok_id != 0 && tok_id != 2) {
                    next_hyp.ys.push_back(tok_id);
                    next_hyp.timestamps.push_back(st.frame_offset + t);
                    next_hyp.token_probs.push_back(std::clamp(std::exp(token_lp), 0.0f, 1.0f));
                    if (cg != nullptr) {
                        auto res = cg->forward_one_step(next_hyp.context_state, tok_id);
                        ctx_bonus = res.first;
                        next_hyp.context_state = res.second;
                    }
                }
                next_hyp.log_prob = static_cast<double>(combined[static_cast<size_t>(flat)] + ctx_bonus);

                std::string key = next_hyp.key();
                auto existing = st.hyps.find(key);
                if (existing == st.hyps.end()) {
                    st.hyps.emplace(std::move(key), std::move(next_hyp));
                } else {
                    existing->second.log_prob =
                        log_add_double(existing->second.log_prob, next_hyp.log_prob);
                }
            }
        }
        st.frame_offset += encoder_out.h;
    }

    bool drain_ready_chunks(ZipformerStreamState& st, const ContextGraph* cg, bool* any_decoded) {
        const int32_t seg = segment_frames();
        const int32_t off = offset_frames();
        const int32_t feat_dim = st.fbank->Dim();

        while (st.num_processed_frames + seg <= st.fbank->NumFramesReady()) {
            ncnn::Mat features(feat_dim, seg);
            for (int32_t i = 0; i < seg; ++i) {
                const float* f = st.fbank->GetFrame(st.num_processed_frames + i);
                std::memcpy(features.row(i), f, static_cast<size_t>(feat_dim) * sizeof(float));
            }
            st.fbank->Pop(off);
            st.num_processed_frames += off;

            ncnn::Mat enc_out;
            if (!run_encoder_step(features, st.encoder_states, enc_out)) {
                return false;
            }

            if (cg != nullptr) {
                decode_beam_chunk(enc_out, st, cg);
            } else {
                decode_greedy_chunk(enc_out, st);
            }
            if (any_decoded != nullptr) {
                *any_decoded = true;
            }
        }
        return true;
    }

    void materialize_transcript(
        const ZipformerStreamState& st,
        const ContextGraph* cg,
        bool finalize_cg,
        vf_transcript_view_t* out_view
    ) {
        arena.clear();
        std::vector<int32_t> tokens;
        std::vector<int32_t> timestamps;
        std::vector<float> probs;

        if (cg != nullptr && !st.hyps.empty()) {
            const BeamHyp* best = nullptr;
            double best_score = -std::numeric_limits<double>::infinity();
            for (const auto& kv : st.hyps) {
                double lp = kv.second.log_prob;
                if (finalize_cg) {
                    lp += static_cast<double>(cg->finalize(kv.second.context_state).first);
                }
                const double norm_score = lp / static_cast<double>(kv.second.ys.size());
                if (norm_score > best_score) {
                    best_score = norm_score;
                    best = &kv.second;
                }
            }
            if (best != nullptr && best->ys.size() > static_cast<size_t>(context_size)) {
                tokens.assign(best->ys.begin() + context_size, best->ys.end());
                timestamps = best->timestamps;
                probs = best->token_probs;
            }
        } else if (st.greedy_tokens.size() > static_cast<size_t>(context_size)) {
            tokens.assign(st.greedy_tokens.begin() + context_size, st.greedy_tokens.end());
            timestamps = st.greedy_timestamps;
            probs = st.greedy_probs;
        }

        arena.token_texts.reserve(tokens.size());
        arena.token_spans.reserve(tokens.size());

        for (size_t i = 0; i < tokens.size(); ++i) {
            const std::string* sym = symbols.find_sym(tokens[i]);
            if (sym == nullptr || sym->empty()) {
                continue;
            }
            std::string piece = *sym;
            if (arena.text.empty() && !piece.empty() && piece[0] == ' ') {
                piece.erase(0, 1);
            }
            if (piece.empty()) {
                continue;
            }
            arena.text.append(piece);

            const uint64_t start_ms =
                (i < timestamps.size() && timestamps[i] > 0)
                    ? static_cast<uint64_t>(timestamps[i]) * 40ull
                    : 0ull;
            const uint64_t end_ms =
                (i + 1 < timestamps.size() && static_cast<uint64_t>(timestamps[i + 1]) * 40ull > start_ms)
                    ? static_cast<uint64_t>(timestamps[i + 1]) * 40ull
                    : start_ms + 40ull;
            const float conf = (i < probs.size()) ? probs[i] : 1.0f;

            arena.token_texts.push_back(std::move(piece));
            vf_token_span_c_t span{};
            span.start_ms = start_ms;
            span.end_ms = end_ms;
            span.confidence = conf;
            arena.token_spans.push_back(span);
        }

        arena.export_view(out_view);
    }
};

extern "C" {

int32_t vf_sensevoice_create(
    const vf_sensevoice_config_t* config,
    vf_sensevoice_handle_t** out_handle
) {
    if (config == nullptr || out_handle == nullptr || config->param_path == nullptr ||
        config->bin_path == nullptr || config->tokens_path == nullptr) {
        voxflow_bridge::set_last_error("vf_sensevoice_create received null configuration or path");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    *out_handle = nullptr;

    try {
        auto handle = std::make_unique<vf_sensevoice_handle>();
        if (!handle->symbols.load(config->tokens_path)) {
            voxflow_bridge::set_last_error(
                std::string("failed to load SenseVoice tokens: ") + config->tokens_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        voxflow_bridge::apply_exec_options(handle->net.opt, config->opt, true);
        // sherpa-ncnn SenseVoice exports expect unpacked 2D activation rows for dynamic INT8
        // Gemm (param 18=2) and 32-bit integer prompt IDs on Embed (in1).
        handle->net.opt.use_packing_layout = false;
        handle->net.opt.use_fp16_packed = false;
        handle->net.opt.use_fp16_storage = false;
        handle->net.opt.use_bf16_storage = false;
        handle->net.opt.blob_allocator = &handle->blob_pool;
        handle->net.opt.workspace_allocator = &handle->workspace_pool;

#if NCNN_VULKAN
        if (handle->net.opt.use_vulkan_compute) {
            const ncnn::GpuInfo& ginfo = ncnn::get_gpu_info(handle->net.opt.vulkan_device_index);
            if (!ginfo.prefer_shader_local_memory() && !ginfo.support_int8_cooperative_matrix()) {
                // Tencent/ncnn 20261020 gemm_int8.comp fails SPIR-V compilation (`'gx4' : redefinition`)
                // when both `NCNN_shader_local_memory` and `int8_cooperative_matrix` are inactive.
                handle->net.register_custom_layer(
                    "Gemm",
                    [](void*) -> ncnn::Layer* { return ncnn::create_layer_cpu("Gemm"); }
                );
            }
        }
#endif

        if (handle->net.load_param(config->param_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load SenseVoice param: ") + config->param_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        if (handle->net.load_model(config->bin_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load SenseVoice bin: ") + config->bin_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        *out_handle = handle.release();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_MODEL_LOAD;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_sensevoice_create");
        return VF_NCNN_ERR_MODEL_LOAD;
    }
}

void vf_sensevoice_destroy(vf_sensevoice_handle_t* handle) {
    delete handle;
}

size_t select_sensevoice_chunk_end(const std::vector<float>& pcm, size_t offset) {
    constexpr size_t kMaxWindowSamples = 480000;
    constexpr size_t kSearchStartSamples = 320000;
    constexpr size_t kSearchEndSamples = 464000;
    constexpr size_t kProbeFrameSamples = 320;

    const size_t remaining = pcm.size() - offset;
    if (remaining <= kMaxWindowSamples) {
        return pcm.size();
    }

    const size_t search_begin = offset + kSearchStartSamples;
    const size_t search_end = std::min(pcm.size(), offset + kSearchEndSamples);
    if (search_begin + kProbeFrameSamples >= search_end) {
        return std::min(pcm.size(), offset + kMaxWindowSamples);
    }

    size_t best_split = search_end;
    double best_energy = std::numeric_limits<double>::infinity();
    for (size_t pos = search_begin; pos + kProbeFrameSamples <= search_end; pos += kProbeFrameSamples) {
        double sum_sq = 0.0;
        for (size_t i = 0; i < kProbeFrameSamples; ++i) {
            const double v = static_cast<double>(pcm[pos + i]);
            sum_sq += v * v;
        }
        if (sum_sq < best_energy) {
            best_energy = sum_sq;
            best_split = pos + (kProbeFrameSamples / 2);
        }
    }
    return best_split;
}

int32_t decode_sensevoice_window(
    vf_sensevoice_handle_t* handle,
    const float* window_pcm,
    size_t window_count,
    uint64_t time_offset_ms,
    int32_t language_id,
    uint8_t use_itn
) {
    if (window_count == 0) {
        return VF_NCNN_OK;
    }

    std::vector<float> slice_vec;
    const std::vector<float>* pcm_ref = nullptr;
    if (window_count < 400) {
        slice_vec.assign(400, 0.0f);
        std::memcpy(slice_vec.data(), window_pcm, window_count * sizeof(float));
        pcm_ref = &slice_vec;
    } else {
        slice_vec.assign(window_pcm, window_pcm + window_count);
        pcm_ref = &slice_vec;
    }

    const int32_t raw_frames =
        knf::NumFrames(static_cast<int64_t>(pcm_ref->size()), handle->fbank_opts.frame_opts, true);
    if (raw_frames <= 0) {
        return VF_NCNN_OK;
    }

    constexpr int32_t kFeatDim = 80;
    constexpr int32_t kLfrWindow = 7;
    constexpr int32_t kLfrShift = 6;
    constexpr int32_t kLfrDim = kFeatDim * kLfrWindow;

    const int32_t padded_frames = std::max<int32_t>(raw_frames, kLfrWindow);
    std::vector<float>& raw_buf = handle->raw_fbank_scratch;
    raw_buf.resize(static_cast<size_t>(padded_frames * kFeatDim));
    const int32_t omp_threads = std::max<int32_t>(1, handle->net.opt.num_threads);
    #pragma omp parallel num_threads(omp_threads)
    {
        std::vector<float> local_window(
            static_cast<size_t>(handle->fbank_opts.frame_opts.PaddedWindowSize()),
            0.0f
        );
        #pragma omp for schedule(static)
        for (int32_t f = 0; f < raw_frames; ++f) {
            std::fill(local_window.begin(), local_window.end(), 0.0f);
            knf::ExtractWindow(
                0,
                *pcm_ref,
                f,
                handle->fbank_opts.frame_opts,
                handle->fbank_window,
                &local_window,
                nullptr
            );
            handle->fbank_computer.Compute(
                0.0f,
                1.0f,
                &local_window,
                raw_buf.data() + static_cast<size_t>(f * kFeatDim)
            );
        }
    }
    for (int32_t f = raw_frames; f < padded_frames; ++f) {
        std::memcpy(
            raw_buf.data() + static_cast<size_t>(f * kFeatDim),
            raw_buf.data() + static_cast<size_t>((raw_frames - 1) * kFeatDim),
            static_cast<size_t>(kFeatDim) * sizeof(float)
        );
    }

    const int32_t lfr_frames = (padded_frames - kLfrWindow) / kLfrShift + 1;
    ncnn::Mat lfr(kLfrDim, lfr_frames);
    for (int32_t i = 0; i < lfr_frames; ++i) {
        const float* src = raw_buf.data() + static_cast<size_t>(i * kLfrShift * kFeatDim);
        std::memcpy(lfr.row(i), src, static_cast<size_t>(kLfrDim) * sizeof(float));
    }

    ncnn::Mat prompt(4);
    int32_t* p_prompt = prompt;
    p_prompt[0] = language_id;
    p_prompt[1] = 1;
    p_prompt[2] = 2;
    p_prompt[3] = (use_itn != 0) ? 14 : 15;

    ncnn::Mat pos = handle->pos_encoder.encode(lfr.h + 4);

    ncnn::Extractor ex = handle->net.create_extractor();
    if (ex.input("in0", lfr) != 0 || ex.input("in1", prompt) != 0 || ex.input("in2", pos) != 0) {
        voxflow_bridge::set_last_error("SenseVoice extractor input failed");
        return VF_NCNN_ERR_INFERENCE;
    }

    ncnn::Mat logits;
    if (ex.extract("out0", logits) != 0 || logits.empty()) {
        voxflow_bridge::set_last_error("SenseVoice extractor output failed");
        return VF_NCNN_ERR_INFERENCE;
    }

    struct RawCtcEmit {
        int32_t token_id;
        int32_t frame;
        float confidence;
    };
    const int32_t num_t = logits.h;
    const int32_t vocab_size = logits.w;
    std::vector<int32_t> frame_argmax(static_cast<size_t>(num_t), 0);
    std::vector<float> frame_maxval(static_cast<size_t>(num_t), 0.0f);

    #pragma omp parallel for schedule(static) num_threads(omp_threads)
    for (int32_t t = 0; t < num_t; ++t) {
        const float* row = logits.row(t);
        const float* max_it = std::max_element(row, row + vocab_size);
        frame_argmax[static_cast<size_t>(t)] = static_cast<int32_t>(std::distance(row, max_it));
        frame_maxval[static_cast<size_t>(t)] = *max_it;
    }

    std::vector<RawCtcEmit> emits;
    int32_t prev_id = -1;
    for (int32_t t = 0; t < num_t; ++t) {
        const int32_t y = frame_argmax[static_cast<size_t>(t)];
        if (y != 0 && y != prev_id) {
            const float* row = logits.row(t);
            const float max_v = frame_maxval[static_cast<size_t>(t)];
            const float cutoff = max_v - 12.0f;
            float sum_exp = 0.0f;
            for (int32_t v = 0; v < vocab_size; ++v) {
                const float rv = row[v];
                if (rv > cutoff) {
                    sum_exp += std::exp(rv - max_v);
                }
            }
            const float conf = (sum_exp > 0.0f) ? (1.0f / sum_exp) : 1.0f;
            emits.push_back(RawCtcEmit{y, t, conf});
        }
        prev_id = y;
    }

    std::vector<size_t> content_indices;
    content_indices.reserve(emits.size());
    for (size_t i = 0; i < emits.size(); ++i) {
        const std::string* sym = handle->symbols.find_sym(emits[i].token_id);
        if (sym == nullptr || sym->empty()) {
            continue;
        }
        if (*sym == "<unk>" || *sym == "<s>" || *sym == "</s>") {
            continue;
        }
        if (is_control_tag(*sym)) {
            if (handle->arena.lang.empty() && emits[i].token_id >= 24884 &&
                emits[i].token_id <= 24983) {
                handle->arena.lang = sym->substr(2, sym->size() - 4);
            }
            continue;
        }
        content_indices.push_back(i);
    }

    bool first_in_chunk = true;
    for (size_t idx = 0; idx < content_indices.size(); ++idx) {
        const RawCtcEmit& cur = emits[content_indices[idx]];
        const std::string* sym = handle->symbols.find_sym(cur.token_id);
        if (sym == nullptr) {
            continue;
        }
        std::string piece = *sym;
        if (first_in_chunk && !handle->arena.text.empty()) {
            const auto prev_byte = static_cast<unsigned char>(handle->arena.text.back());
            const auto next_byte = piece.empty() ? 0u : static_cast<unsigned char>(piece.front());
            if (prev_byte != ' ' && next_byte != ' ' && prev_byte < 0x80 && next_byte < 0x80) {
                piece.insert(piece.begin(), ' ');
            }
        } else if (handle->arena.text.empty() && !piece.empty() && piece[0] == ' ') {
            piece.erase(0, 1);
        }
        if (piece.empty()) {
            continue;
        }
        first_in_chunk = false;
        handle->arena.text.append(piece);

        const int32_t acoustic_frame = std::max<int32_t>(0, cur.frame - 4);
        const uint64_t start_ms = time_offset_ms + static_cast<uint64_t>(acoustic_frame) * 60ull;
        uint64_t end_ms = start_ms + 60ull;
        if (idx + 1 < content_indices.size()) {
            const int32_t next_frame =
                std::max<int32_t>(0, emits[content_indices[idx + 1]].frame - 4);
            const uint64_t next_ms = time_offset_ms + static_cast<uint64_t>(next_frame) * 60ull;
            if (next_ms > start_ms) {
                end_ms = std::min<uint64_t>(next_ms, start_ms + 240ull);
            }
        }

        handle->arena.token_texts.push_back(std::move(piece));
        vf_token_span_c_t span{};
        span.start_ms = start_ms;
        span.end_ms = end_ms;
        span.confidence = cur.confidence;
        handle->arena.token_spans.push_back(span);
    }

    return VF_NCNN_OK;
}

int32_t vf_sensevoice_decode(
    vf_sensevoice_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    int32_t language_id,
    uint8_t use_itn,
    vf_transcript_view_t* out_view
) {
    if (handle == nullptr || out_view == nullptr || (sample_count > 0 && pcm_samples == nullptr)) {
        voxflow_bridge::set_last_error("vf_sensevoice_decode received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        handle->arena.clear();
        if (sample_count == 0) {
            handle->arena.export_view(out_view);
            return VF_NCNN_OK;
        }

        std::vector<float>& pcm = handle->pcm_scratch;
        if (sample_rate_hz == 16000 || sample_rate_hz == 0) {
            pcm.resize(std::max<size_t>(sample_count, 400));
            for (size_t i = 0; i < sample_count; ++i) {
                pcm[i] = pcm_samples[i] * 32768.0f;
            }
            if (sample_count < 400) {
                std::fill(pcm.begin() + static_cast<ptrdiff_t>(sample_count), pcm.end(), 0.0f);
            }
        } else {
            pcm = resample_to_16khz(pcm_samples, sample_count, sample_rate_hz);
            if (pcm.size() < 400) {
                pcm.resize(400, 0.0f);
            }
            for (float& s : pcm) {
                s *= 32768.0f;
            }
        }

        size_t offset = 0;
        while (offset < pcm.size()) {
            const size_t end = select_sensevoice_chunk_end(pcm, offset);
            const uint64_t offset_ms = (static_cast<uint64_t>(offset) * 1000ull) / 16000ull;
            const int32_t status = decode_sensevoice_window(
                handle,
                pcm.data() + offset,
                end - offset,
                offset_ms,
                language_id,
                use_itn
            );
            if (status != VF_NCNN_OK) {
                return status;
            }
            offset = end;
        }

        handle->arena.export_view(out_view);
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_sensevoice_decode");
        return VF_NCNN_ERR_INFERENCE;
    }
}

int32_t vf_zipformer_create(
    const vf_zipformer_config_t* config,
    vf_zipformer_handle_t** out_handle
) {
    if (config == nullptr || out_handle == nullptr || config->encoder_param_path == nullptr ||
        config->encoder_bin_path == nullptr || config->decoder_param_path == nullptr ||
        config->decoder_bin_path == nullptr || config->joiner_param_path == nullptr ||
        config->joiner_bin_path == nullptr || config->tokens_path == nullptr) {
        voxflow_bridge::set_last_error("vf_zipformer_create received null configuration or path");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    *out_handle = nullptr;

    try {
        auto handle = std::make_unique<vf_zipformer_handle>();
        handle->num_active_paths = (config->num_active_paths > 0) ? config->num_active_paths : 4;

        if (!handle->symbols.load(config->tokens_path)) {
            voxflow_bridge::set_last_error(
                std::string("failed to load Zipformer tokens: ") + config->tokens_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        voxflow_bridge::apply_exec_options(handle->encoder.opt, config->opt, true);
        voxflow_bridge::apply_exec_options(handle->decoder.opt, config->opt, true);
        voxflow_bridge::apply_exec_options(handle->joiner.opt, config->opt, true);
        // Zipformer custom layers (PoolingModuleNoProj, TensorAsStrided, SimpleUpsample) and
        // decoder Embed operate directly on 4-byte elements without support_fp16_storage.
        handle->encoder.opt.use_fp16_packed = false;
        handle->encoder.opt.use_fp16_storage = false;
        handle->decoder.opt.use_fp16_packed = false;
        handle->decoder.opt.use_fp16_storage = false;
        handle->joiner.opt.use_fp16_packed = false;
        handle->joiner.opt.use_fp16_storage = false;

        register_zipformer_custom_layers(handle->encoder);

        if (handle->encoder.load_param(config->encoder_param_path) != 0 ||
            handle->encoder.load_model(config->encoder_bin_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load Zipformer encoder: ") + config->encoder_param_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        if (handle->decoder.load_param(config->decoder_param_path) != 0 ||
            handle->decoder.load_model(config->decoder_bin_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load Zipformer decoder: ") + config->decoder_param_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        if (handle->joiner.load_param(config->joiner_param_path) != 0 ||
            handle->joiner.load_model(config->joiner_bin_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load Zipformer joiner: ") + config->joiner_param_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        bool found_meta = false;
        for (const auto* layer : handle->encoder.layers()) {
            if (layer->type == "SherpaMetaData" && layer->name == "sherpa_meta_data1") {
                const auto* meta = reinterpret_cast<const SherpaMetaDataLayer*>(layer);
                if (meta->arg0 != 2 || meta->arg15 < 1) {
                    voxflow_bridge::set_last_error("unsupported SherpaMetaData model type/version");
                    return VF_NCNN_ERR_MODEL_LOAD;
                }
                handle->decode_chunk_length = meta->arg1;
                handle->num_left_chunks = meta->arg2;
                handle->pad_length = meta->arg3;

                const auto copy_vec = [](const ncnn::Mat& m) {
                    const auto* ptr = static_cast<const int32_t*>(m);
                    return std::vector<int32_t>(ptr, ptr + m.w);
                };
                handle->num_encoder_layers = copy_vec(meta->arg16);
                handle->encoder_dims = copy_vec(meta->arg17);
                handle->attention_dims = copy_vec(meta->arg18);
                handle->downsampling_factors = copy_vec(meta->arg19);
                handle->cnn_module_kernels = copy_vec(meta->arg20);
                found_meta = true;
                break;
            }
        }

        if (!found_meta || handle->num_encoder_layers.empty()) {
            voxflow_bridge::set_last_error("Zipformer encoder missing sherpa_meta_data1 layer");
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        const size_t n_io = 1 + handle->num_encoder_layers.size() * 7;
        handle->encoder_in_idx.assign(n_io, -1);
        handle->encoder_out_idx.assign(n_io, -1);

        const auto& enc_blobs = handle->encoder.blobs();
        for (size_t i = 0; i < enc_blobs.size(); ++i) {
            int32_t parsed = -1;
            if (parse_prefixed_index(enc_blobs[i].name, "in", &parsed) &&
                parsed >= 0 && static_cast<size_t>(parsed) < n_io) {
                handle->encoder_in_idx[static_cast<size_t>(parsed)] = static_cast<int32_t>(i);
            } else if (parse_prefixed_index(enc_blobs[i].name, "out", &parsed) &&
                       parsed >= 0 && static_cast<size_t>(parsed) < n_io) {
                handle->encoder_out_idx[static_cast<size_t>(parsed)] = static_cast<int32_t>(i);
            }
        }

        for (size_t i = 0; i < n_io; ++i) {
            if (handle->encoder_in_idx[i] < 0 || handle->encoder_out_idx[i] < 0) {
                voxflow_bridge::set_last_error("Zipformer encoder missing state blob mapping");
                return VF_NCNN_ERR_MODEL_LOAD;
            }
        }

        const auto& dec_blobs = handle->decoder.blobs();
        for (size_t i = 0; i < dec_blobs.size(); ++i) {
            if (dec_blobs[i].name == "in0") {
                handle->decoder_in_idx = static_cast<int32_t>(i);
            } else if (dec_blobs[i].name == "out0") {
                handle->decoder_out_idx = static_cast<int32_t>(i);
            }
        }

        const auto& join_blobs = handle->joiner.blobs();
        for (size_t i = 0; i < join_blobs.size(); ++i) {
            if (join_blobs[i].name == "in0") {
                handle->joiner_enc_idx = static_cast<int32_t>(i);
            } else if (join_blobs[i].name == "in1") {
                handle->joiner_dec_idx = static_cast<int32_t>(i);
            } else if (join_blobs[i].name == "out0") {
                handle->joiner_out_idx = static_cast<int32_t>(i);
            }
        }

        if (handle->decoder_in_idx < 0 || handle->decoder_out_idx < 0 ||
            handle->joiner_enc_idx < 0 || handle->joiner_dec_idx < 0 ||
            handle->joiner_out_idx < 0) {
            voxflow_bridge::set_last_error("Zipformer decoder/joiner missing in0/in1/out0 blobs");
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        handle->reset_stream_state(handle->live, handle->context_graph.get());
        *out_handle = handle.release();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_MODEL_LOAD;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_zipformer_create");
        return VF_NCNN_ERR_MODEL_LOAD;
    }
}

void vf_zipformer_destroy(vf_zipformer_handle_t* handle) {
    delete handle;
}

int32_t vf_zipformer_reset(vf_zipformer_handle_t* handle) {
    if (handle == nullptr) {
        voxflow_bridge::set_last_error("vf_zipformer_reset received null handle");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    try {
        handle->reset_stream_state(handle->live, handle->context_graph.get());
        handle->arena.clear();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_zipformer_reset");
        return VF_NCNN_ERR_INFERENCE;
    }
}

int32_t vf_zipformer_set_hotwords(
    vf_zipformer_handle_t* handle,
    const vf_hotword_entry_c_t* entries,
    size_t entry_count
) {
    if (handle == nullptr || (entry_count > 0 && entries == nullptr)) {
        voxflow_bridge::set_last_error("vf_zipformer_set_hotwords received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    try {
        if (entry_count == 0) {
            handle->context_graph.reset();
            handle->reset_stream_state(handle->live, nullptr);
            return VF_NCNN_OK;
        }

        std::vector<std::vector<int32_t>> token_seqs;
        std::vector<float> scores;
        token_seqs.reserve(entry_count);
        scores.reserve(entry_count);

        for (size_t i = 0; i < entry_count; ++i) {
            if (entries[i].phrase_utf8 == nullptr || entries[i].phrase_len == 0) {
                continue;
            }
            std::string phrase(entries[i].phrase_utf8, entries[i].phrase_len);
            std::vector<int32_t> ids = handle->symbols.encode_hotword(phrase);
            if (!ids.empty()) {
                token_seqs.push_back(std::move(ids));
                scores.push_back(entries[i].boost_score > 0.0f ? entries[i].boost_score : 2.0f);
            }
        }

        if (token_seqs.empty()) {
            handle->context_graph.reset();
        } else {
            handle->context_graph = std::make_unique<ContextGraph>(token_seqs, scores);
        }
        handle->reset_stream_state(handle->live, handle->context_graph.get());
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_zipformer_set_hotwords");
        return VF_NCNN_ERR_INFERENCE;
    }
}

int32_t vf_zipformer_push_audio(
    vf_zipformer_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint8_t* out_updated,
    vf_transcript_view_t* out_view
) {
    if (handle == nullptr || out_updated == nullptr || out_view == nullptr ||
        (sample_count > 0 && pcm_samples == nullptr)) {
        voxflow_bridge::set_last_error("vf_zipformer_push_audio received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        *out_updated = 0;
        if (sample_count > 0) {
            std::vector<float> resampled =
                resample_to_16khz(pcm_samples, sample_count, sample_rate_hz);
            handle->live.fbank->AcceptWaveform(
                16000.0f, resampled.data(), static_cast<int32_t>(resampled.size())
            );
        }

        bool decoded_any = false;
        if (!handle->drain_ready_chunks(
                handle->live, handle->context_graph.get(), &decoded_any
            )) {
            voxflow_bridge::set_last_error("Zipformer streaming encoder forward failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        *out_updated = static_cast<uint8_t>(decoded_any ? 1 : 0);
        handle->materialize_transcript(
            handle->live, handle->context_graph.get(), false, out_view
        );
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_zipformer_push_audio");
        return VF_NCNN_ERR_INFERENCE;
    }
}

int32_t vf_zipformer_finish(
    vf_zipformer_handle_t* handle,
    vf_transcript_view_t* out_view
) {
    if (handle == nullptr || out_view == nullptr) {
        voxflow_bridge::set_last_error("vf_zipformer_finish received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        std::vector<float> tail_silence(7200, 0.0f);
        handle->live.fbank->AcceptWaveform(
            16000.0f, tail_silence.data(), static_cast<int32_t>(tail_silence.size())
        );
        handle->live.fbank->InputFinished();

        if (!handle->drain_ready_chunks(handle->live, handle->context_graph.get(), nullptr)) {
            voxflow_bridge::set_last_error("Zipformer finish encoder forward failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        handle->materialize_transcript(
            handle->live, handle->context_graph.get(), true, out_view
        );
        handle->reset_stream_state(handle->live, handle->context_graph.get());
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_zipformer_finish");
        return VF_NCNN_ERR_INFERENCE;
    }
}

int32_t vf_zipformer_decode_full(
    vf_zipformer_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint8_t apply_hotwords,
    vf_transcript_view_t* out_view
) {
    if (handle == nullptr || out_view == nullptr || (sample_count > 0 && pcm_samples == nullptr)) {
        voxflow_bridge::set_last_error("vf_zipformer_decode_full received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        if (sample_count == 0) {
            handle->arena.clear();
            handle->arena.export_view(out_view);
            return VF_NCNN_OK;
        }

        const ContextGraph* cg = (apply_hotwords != 0) ? handle->context_graph.get() : nullptr;
        ZipformerStreamState temp;
        handle->reset_stream_state(temp, cg);

        std::vector<float> resampled = resample_to_16khz(pcm_samples, sample_count, sample_rate_hz);
        temp.fbank->AcceptWaveform(
            16000.0f, resampled.data(), static_cast<int32_t>(resampled.size())
        );

        std::vector<float> tail_silence(7200, 0.0f);
        temp.fbank->AcceptWaveform(
            16000.0f, tail_silence.data(), static_cast<int32_t>(tail_silence.size())
        );
        temp.fbank->InputFinished();

        if (!handle->drain_ready_chunks(temp, cg, nullptr)) {
            voxflow_bridge::set_last_error("Zipformer full decode encoder forward failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        handle->materialize_transcript(temp, cg, true, out_view);
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_zipformer_decode_full");
        return VF_NCNN_ERR_INFERENCE;
    }
}

}
