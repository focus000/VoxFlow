#include "bridge_internal.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <fstream>
#include <limits>
#include <memory>
#include <queue>
#include <sstream>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

#if defined(_WIN32)
#include <windows.h>
#else
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

#if defined(__APPLE__)
#include <dispatch/dispatch.h>
#endif

#if defined(__ARM_NEON)
#include <arm_neon.h>
#endif

#if defined(__x86_64__) || defined(_M_X64)
#include <immintrin.h>
#endif

#if defined(_OPENMP)
#include <omp.h>
#endif

#include "allocator.h"
#include "cpu.h"
#include "mat.h"
#include "net.h"

namespace {

constexpr int32_t kQwenVocabSize = 151936;
constexpr int32_t kQwenHiddenDim = 1024;
constexpr int32_t kQwenDefaultLayers = 28;
constexpr int32_t kQwenDefaultHeadDim = 128;
constexpr float kQwenDefaultRopeTheta = 100000.0f;
constexpr uint32_t kNcnnBf16Tag = 0x01348B83u;
constexpr uint32_t kNcnnFp16Tag = 0x01306B47u;

const std::array<const char*, 26> kQwenSpecialTokens = {
    "<|endoftext|>",
    "<|im_start|>",
    "<|im_end|>",
    "<|object_ref_start|>",
    "<|object_ref_end|>",
    "<|box_start|>",
    "<|box_end|>",
    "<|quad_start|>",
    "<|quad_end|>",
    "<|vision_start|>",
    "<|vision_end|>",
    "<|vision_pad|>",
    "<|image_pad|>",
    "<|video_pad|>",
    "<tool_call>",
    "</tool_call>",
    "<|fim_prefix|>",
    "<|fim_middle|>",
    "<|fim_suffix|>",
    "<|fim_pad|>",
    "<|repo_name|>",
    "<|file_sep|>",
    "<tool_response>",
    "</tool_response>",
    "<think>",
    "</think>",
};

const char* system_prompt_for_profile(uint32_t profile_tag) noexcept {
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

inline float bf16_to_fp32(uint16_t bits16) noexcept {
    const uint32_t bits32 = static_cast<uint32_t>(bits16) << 16;
    float out = 0.0f;
    std::memcpy(&out, &bits32, sizeof(float));
    return out;
}

inline float fp16_to_fp32_scalar(uint16_t h) noexcept {
    const uint32_t sign = static_cast<uint32_t>(h & 0x8000u) << 16;
    uint32_t exp = (h >> 10) & 0x1Fu;
    uint32_t mant = h & 0x03FFu;
    uint32_t bits = 0;
    if (exp == 0) {
        if (mant == 0) {
            bits = sign;
        } else {
            exp = 1;
            while ((mant & 0x0400u) == 0) {
                mant <<= 1;
                --exp;
            }
            mant &= 0x03FFu;
            bits = sign | ((exp + (127 - 15)) << 23) | (mant << 13);
        }
    } else if (exp == 31) {
        bits = sign | 0x7F800000u | (mant << 13);
    } else {
        bits = sign | ((exp + (127 - 15)) << 23) | (mant << 13);
    }
    float out = 0.0f;
    std::memcpy(&out, &bits, sizeof(float));
    return out;
}

class ReadOnlyMappedFile {
public:
    ReadOnlyMappedFile() = default;
    ~ReadOnlyMappedFile() { close_map(); }

    ReadOnlyMappedFile(const ReadOnlyMappedFile&) = delete;
    ReadOnlyMappedFile& operator=(const ReadOnlyMappedFile&) = delete;

    bool open_path(const std::string& path) {
        close_map();
#if defined(_WIN32)
        file_handle_ = CreateFileA(
            path.c_str(),
            GENERIC_READ,
            FILE_SHARE_READ,
            nullptr,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            nullptr
        );
        if (file_handle_ == INVALID_HANDLE_VALUE) {
            return false;
        }
        LARGE_INTEGER sz{};
        if (!GetFileSizeEx(file_handle_, &sz) || sz.QuadPart <= 0) {
            close_map();
            return false;
        }
        size_ = static_cast<size_t>(sz.QuadPart);
        map_handle_ = CreateFileMappingA(file_handle_, nullptr, PAGE_READONLY, 0, 0, nullptr);
        if (map_handle_ == nullptr) {
            close_map();
            return false;
        }
        data_ = static_cast<const uint8_t*>(MapViewOfFile(map_handle_, FILE_MAP_READ, 0, 0, 0));
        if (data_ == nullptr) {
            close_map();
            return false;
        }
        return true;
#else
        fd_ = ::open(path.c_str(), O_RDONLY);
        if (fd_ < 0) {
            return false;
        }
        struct stat st {};
        if (::fstat(fd_, &st) != 0 || st.st_size <= 0) {
            close_map();
            return false;
        }
        size_ = static_cast<size_t>(st.st_size);
        void* mapped = ::mmap(nullptr, size_, PROT_READ, MAP_PRIVATE, fd_, 0);
        if (mapped == MAP_FAILED) {
            close_map();
            return false;
        }
        data_ = static_cast<const uint8_t*>(mapped);
        return true;
#endif
    }

    void close_map() noexcept {
#if defined(_WIN32)
        if (data_ != nullptr) {
            UnmapViewOfFile(data_);
            data_ = nullptr;
        }
        if (map_handle_ != nullptr) {
            CloseHandle(map_handle_);
            map_handle_ = nullptr;
        }
        if (file_handle_ != INVALID_HANDLE_VALUE) {
            CloseHandle(file_handle_);
            file_handle_ = INVALID_HANDLE_VALUE;
        }
#else
        if (data_ != nullptr && size_ > 0) {
            ::munmap(const_cast<uint8_t*>(data_), size_);
            data_ = nullptr;
        }
        if (fd_ >= 0) {
            ::close(fd_);
            fd_ = -1;
        }
#endif
        size_ = 0;
    }

    const uint8_t* data() const noexcept { return data_; }
    size_t size() const noexcept { return size_; }

private:
    const uint8_t* data_ = nullptr;
    size_t size_ = 0;
#if defined(_WIN32)
    HANDLE file_handle_ = INVALID_HANDLE_VALUE;
    HANDLE map_handle_ = nullptr;
#else
    int fd_ = -1;
#endif
};

class MappedEmbedLmHead {
public:
    bool load(const std::string& bin_path, int32_t vocab_size, int32_t hidden_dim) {
        if (!mapped_.open_path(bin_path)) {
            return false;
        }
        const size_t expected_bytes =
            sizeof(uint32_t) + static_cast<size_t>(vocab_size) * static_cast<size_t>(hidden_dim) * sizeof(uint16_t);
        if (mapped_.size() < expected_bytes) {
            return false;
        }
        uint32_t tag = 0;
        std::memcpy(&tag, mapped_.data(), sizeof(uint32_t));
        if (tag != kNcnnBf16Tag && tag != kNcnnFp16Tag) {
            return false;
        }
        is_bf16_ = (tag == kNcnnBf16Tag);
        vocab_size_ = vocab_size;
        hidden_dim_ = hidden_dim;
        weights_u16_ = reinterpret_cast<const uint16_t*>(mapped_.data() + sizeof(uint32_t));
        return true;
    }

    ncnn::Mat embed_tokens(const int32_t* ids, size_t count) const {
        ncnn::Mat out(hidden_dim_, static_cast<int>(count));
        for (size_t i = 0; i < count; ++i) {
            int32_t tok = ids[i];
            if (tok < 0) {
                tok = 0;
            } else if (tok >= vocab_size_) {
                tok = vocab_size_ - 1;
            }
            const uint16_t* src = weights_u16_ + static_cast<size_t>(tok) * static_cast<size_t>(hidden_dim_);
            float* dst = out.row(static_cast<int>(i));
            if (is_bf16_) {
                for (int32_t j = 0; j < hidden_dim_; ++j) {
                    dst[j] = bf16_to_fp32(src[j]);
                }
            } else {
                for (int32_t j = 0; j < hidden_dim_; ++j) {
                    dst[j] = fp16_to_fp32_scalar(src[j]);
                }
            }
        }
        return out;
    }

    int32_t argmax_next_token(
        const float* hidden,
        const std::vector<int32_t>& generated,
        int32_t num_threads
    ) const {
        std::array<int32_t, 8> cycle_ban{};
        size_t cycle_ban_count = 0;
        const size_t n = generated.size();
        for (size_t cycle_len = 1; cycle_len <= 16 && n >= 2 * cycle_len && cycle_ban_count < cycle_ban.size(); ++cycle_len) {
            bool repeated = true;
            for (size_t k = 0; k < cycle_len; ++k) {
                if (generated[n - 1 - k] != generated[n - 1 - cycle_len - k]) {
                    repeated = false;
                    break;
                }
            }
            if (repeated) {
                cycle_ban[cycle_ban_count++] = generated[n - cycle_len];
            }
        }

        const int32_t threads = std::max<int32_t>(1, num_threads);
        const bool use_x86_avx2 =
#if (defined(__x86_64__) || defined(_M_X64)) && (defined(__GNUC__) || defined(__clang__))
            (ncnn::cpu_support_x86_avx2() != 0);
#else
            false;
#endif
        std::vector<float> best_vals(static_cast<size_t>(threads), -std::numeric_limits<float>::infinity());
        std::vector<int32_t> best_ids(static_cast<size_t>(threads), 0);

        auto eval_slice = [&](int32_t tid, int32_t nthreads) {
            const int32_t chunk = (vocab_size_ + nthreads - 1) / nthreads;
            const int32_t start = tid * chunk;
            const int32_t end = std::min<int32_t>(vocab_size_, start + chunk);

            float local_best = -std::numeric_limits<float>::infinity();
            int32_t local_id = 0;

            for (int32_t row = start; row < end; ++row) {
                const uint16_t* w = weights_u16_ + static_cast<size_t>(row) * static_cast<size_t>(hidden_dim_);
                float dot = 0.0f;
                if (is_bf16_) {
#if (defined(__x86_64__) || defined(_M_X64)) && (defined(__GNUC__) || defined(__clang__))
                    dot = use_x86_avx2 ? dot_bf16_row_avx2(hidden, w, hidden_dim_)
                                       : dot_bf16_row_portable(hidden, w, hidden_dim_);
#else
                    dot = dot_bf16_row_portable(hidden, w, hidden_dim_);
#endif
                } else {
                    dot = dot_fp16_row(hidden, w, hidden_dim_);
                }
                for (size_t c = 0; c < cycle_ban_count; ++c) {
                    if (row == cycle_ban[c]) {
                        dot = (dot < 0.0f) ? (dot * 2.0f) : (dot * 0.5f);
                    }
                }
                if (dot > local_best) {
                    local_best = dot;
                    local_id = row;
                }
            }

            best_vals[static_cast<size_t>(tid)] = local_best;
            best_ids[static_cast<size_t>(tid)] = local_id;
        };

#if defined(__APPLE__)
        if (threads > 1) {
            dispatch_apply(
                static_cast<size_t>(threads),
                dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0),
                ^(size_t tid) {
                    eval_slice(static_cast<int32_t>(tid), threads);
                }
            );
        } else {
            eval_slice(0, 1);
        }
#elif defined(_OPENMP)
        #pragma omp parallel num_threads(threads)
        {
            eval_slice(omp_get_thread_num(), omp_get_num_threads());
        }
#else
        eval_slice(0, 1);
#endif

        float global_best = best_vals[0];
        int32_t global_id = best_ids[0];
        for (int32_t t = 1; t < threads; ++t) {
            const float val = best_vals[static_cast<size_t>(t)];
            const int32_t id = best_ids[static_cast<size_t>(t)];
            if (val > global_best || (val == global_best && id < global_id)) {
                global_best = val;
                global_id = id;
            }
        }
        return global_id;
    }

private:
#if (defined(__x86_64__) || defined(_M_X64)) && (defined(__GNUC__) || defined(__clang__))
    __attribute__((target("avx2,fma")))
    static float dot_bf16_row_avx2(const float* x, const uint16_t* w, int32_t dim) noexcept {
        __m256 acc0 = _mm256_setzero_ps();
        __m256 acc1 = _mm256_setzero_ps();
        int32_t k = 0;
        for (; k + 15 < dim; k += 16) {
            const __m256i raw = _mm256_loadu_si256(reinterpret_cast<const __m256i*>(w + k));
            const __m256 w0 = _mm256_castsi256_ps(
                _mm256_slli_epi32(_mm256_cvtepu16_epi32(_mm256_castsi256_si128(raw)), 16)
            );
            const __m256 w1 = _mm256_castsi256_ps(
                _mm256_slli_epi32(_mm256_cvtepu16_epi32(_mm256_extracti128_si256(raw, 1)), 16)
            );
            acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(x + k), w0, acc0);
            acc1 = _mm256_fmadd_ps(_mm256_loadu_ps(x + k + 8), w1, acc1);
        }
        const __m256 total = _mm256_add_ps(acc0, acc1);
        __m128 lo = _mm256_castps256_ps128(total);
        __m128 hi = _mm256_extractf128_ps(total, 1);
        __m128 s = _mm_add_ps(lo, hi);
        s = _mm_add_ps(s, _mm_movehl_ps(s, s));
        s = _mm_add_ss(s, _mm_shuffle_ps(s, s, 1));
        float sum = _mm_cvtss_f32(s);
        for (; k < dim; ++k) {
            sum += x[k] * bf16_to_fp32(w[k]);
        }
        return sum;
    }
#endif

    static float dot_bf16_row_portable(const float* x, const uint16_t* w, int32_t dim) noexcept {
#if defined(__ARM_NEON)
        float32x4_t acc0 = vdupq_n_f32(0.0f);
        float32x4_t acc1 = vdupq_n_f32(0.0f);
        float32x4_t acc2 = vdupq_n_f32(0.0f);
        float32x4_t acc3 = vdupq_n_f32(0.0f);
        int32_t k = 0;
        for (; k + 15 < dim; k += 16) {
            const uint16x8_t u0 = vld1q_u16(w + k);
            const uint16x8_t u1 = vld1q_u16(w + k + 8);
            const float32x4_t w0 = vreinterpretq_f32_u32(vshll_n_u16(vget_low_u16(u0), 16));
            const float32x4_t w1 = vreinterpretq_f32_u32(vshll_n_u16(vget_high_u16(u0), 16));
            const float32x4_t w2 = vreinterpretq_f32_u32(vshll_n_u16(vget_low_u16(u1), 16));
            const float32x4_t w3 = vreinterpretq_f32_u32(vshll_n_u16(vget_high_u16(u1), 16));
            acc0 = vfmaq_f32(acc0, vld1q_f32(x + k), w0);
            acc1 = vfmaq_f32(acc1, vld1q_f32(x + k + 4), w1);
            acc2 = vfmaq_f32(acc2, vld1q_f32(x + k + 8), w2);
            acc3 = vfmaq_f32(acc3, vld1q_f32(x + k + 12), w3);
        }
        float sum = vaddvq_f32(vaddq_f32(vaddq_f32(acc0, acc1), vaddq_f32(acc2, acc3)));
        for (; k < dim; ++k) {
            sum += x[k] * bf16_to_fp32(w[k]);
        }
        return sum;
#else
        float s0 = 0.0f;
        float s1 = 0.0f;
        float s2 = 0.0f;
        float s3 = 0.0f;
        int32_t k = 0;
        for (; k + 3 < dim; k += 4) {
            s0 += x[k] * bf16_to_fp32(w[k]);
            s1 += x[k + 1] * bf16_to_fp32(w[k + 1]);
            s2 += x[k + 2] * bf16_to_fp32(w[k + 2]);
            s3 += x[k + 3] * bf16_to_fp32(w[k + 3]);
        }
        float sum = (s0 + s1) + (s2 + s3);
        for (; k < dim; ++k) {
            sum += x[k] * bf16_to_fp32(w[k]);
        }
        return sum;
#endif
    }

    static float dot_fp16_row(const float* x, const uint16_t* w, int32_t dim) noexcept {
        float sum = 0.0f;
        for (int32_t k = 0; k < dim; ++k) {
            sum += x[k] * fp16_to_fp32_scalar(w[k]);
        }
        return sum;
    }

    ReadOnlyMappedFile mapped_;
    const uint16_t* weights_u16_ = nullptr;
    int32_t vocab_size_ = 0;
    int32_t hidden_dim_ = 0;
    bool is_bf16_ = true;
};

class QwenBbpeTokenizer {
public:
    bool load(const std::string& vocab_path, const std::string& merges_path) {
        std::ifstream vfs(vocab_path, std::ios::binary);
        if (!vfs.is_open()) {
            return false;
        }
        id_to_token_.clear();
        id_to_token_.reserve(152000);
        token_to_id_.clear();
        token_to_id_.reserve(304000);

        std::string line;
        while (std::getline(vfs, line)) {
            if (!line.empty() && line.back() == '\r') {
                line.pop_back();
            }
            if (line == "\\n") {
                id_to_token_.push_back("\n");
            } else if (line == "\\r") {
                id_to_token_.push_back("\r");
            } else {
                id_to_token_.push_back(line);
            }
        }
        if (id_to_token_.empty()) {
            return false;
        }
        for (size_t i = 0; i < id_to_token_.size(); ++i) {
            token_to_id_.emplace(id_to_token_[i], static_cast<int32_t>(i));
        }

        std::ifstream mfs(merges_path);
        if (!mfs.is_open()) {
            return false;
        }
        merges_rank_.clear();
        merges_rank_.reserve(160000);
        int32_t rank = 0;
        while (std::getline(mfs, line)) {
            if (!line.empty() && line.back() == '\r') {
                line.pop_back();
            }
            if (line.empty() || line[0] == '#') {
                continue;
            }
            std::istringstream iss(line);
            std::string a;
            std::string b;
            if (!(iss >> a >> b)) {
                continue;
            }
            merges_rank_.emplace(pair_key(a, b), rank++);
        }

        special_tokens_.clear();
        special_ids_.clear();
        special_id_set_.clear();
        for (const char* raw_tok : kQwenSpecialTokens) {
            std::string tok(raw_tok);
            int32_t id = -1;
            auto it = token_to_id_.find(tok);
            if (it != token_to_id_.end()) {
                id = it->second;
            } else {
                id = static_cast<int32_t>(id_to_token_.size());
                id_to_token_.push_back(tok);
                token_to_id_.emplace(tok, id);
            }
            special_tokens_.push_back(tok);
            special_ids_.push_back(id);
            special_id_set_.insert(id);
            if (tok == "<|endoftext|>") {
                endoftext_id_ = id;
            } else if (tok == "<|im_end|>") {
                im_end_id_ = id;
            } else if (tok == "<think>") {
                think_id_ = id;
            } else if (tok == "</think>") {
                think_end_id_ = id;
            }
        }

        init_byte_maps();
        return true;
    }

    bool is_eos(int32_t id) const noexcept {
        return id == im_end_id_ || id == endoftext_id_;
    }

    int32_t think_id() const noexcept { return think_id_; }
    int32_t think_end_id() const noexcept { return think_end_id_; }

    std::vector<int32_t> encode(const std::string& text) {
        std::vector<int32_t> ids;
        ids.reserve(text.size() / 2 + 16);
        std::string plain_buf;
        plain_buf.reserve(text.size());

        auto flush_plain = [&]() {
            if (plain_buf.empty()) {
                return;
            }
            encode_plain_segment(plain_buf, ids);
            plain_buf.clear();
        };

        size_t i = 0;
        const size_t n = text.size();
        while (i < n) {
            int matched_idx = -1;
            size_t matched_len = 0;
            if (text[i] == '<') {
                for (size_t k = 0; k < special_tokens_.size(); ++k) {
                    const std::string& sp = special_tokens_[k];
                    if (sp.size() > matched_len && i + sp.size() <= n &&
                        text.compare(i, sp.size(), sp) == 0) {
                        matched_idx = static_cast<int>(k);
                        matched_len = sp.size();
                    }
                }
            }
            if (matched_idx >= 0) {
                flush_plain();
                ids.push_back(special_ids_[static_cast<size_t>(matched_idx)]);
                i += matched_len;
            } else {
                plain_buf.push_back(text[i]);
                ++i;
            }
        }
        flush_plain();
        return ids;
    }

    std::string decode(const std::vector<int32_t>& ids) const {
        std::string mapped;
        mapped.reserve(ids.size() * 4);
        for (int32_t id : ids) {
            if (id < 0 || static_cast<size_t>(id) >= id_to_token_.size()) {
                continue;
            }
            if (special_id_set_.count(id) != 0) {
                continue;
            }
            const std::string& tok = id_to_token_[static_cast<size_t>(id)];
            if (tok == "\\n") {
                mapped.push_back('\n');
            } else if (tok == "\\r") {
                mapped.push_back('\r');
            } else if (tok == "\\t") {
                mapped.push_back('\t');
            } else {
                mapped.append(tok);
            }
        }
        return byte_decode(mapped);
    }

private:
    static std::string pair_key(const std::string& a, const std::string& b) {
        std::string key;
        key.reserve(a.size() + 1 + b.size());
        key.append(a);
        key.push_back('\t');
        key.append(b);
        return key;
    }

    static bool next_utf8(const std::string& s, size_t& i, uint32_t& cp, size_t& len) noexcept {
        if (i >= s.size()) {
            return false;
        }
        const auto c0 = static_cast<unsigned char>(s[i]);
        if (c0 < 0x80) {
            cp = c0;
            len = 1;
            ++i;
            return true;
        }
        if ((c0 >> 5) == 0x6 && i + 1 < s.size()) {
            const auto c1 = static_cast<unsigned char>(s[i + 1]);
            if ((c1 & 0xC0) != 0x80) {
                return false;
            }
            cp = ((c0 & 0x1Fu) << 6) | (c1 & 0x3Fu);
            len = 2;
            i += 2;
            return true;
        }
        if ((c0 >> 4) == 0xE && i + 2 < s.size()) {
            const auto c1 = static_cast<unsigned char>(s[i + 1]);
            const auto c2 = static_cast<unsigned char>(s[i + 2]);
            if ((c1 & 0xC0) != 0x80 || (c2 & 0xC0) != 0x80) {
                return false;
            }
            cp = ((c0 & 0x0Fu) << 12) | ((c1 & 0x3Fu) << 6) | (c2 & 0x3Fu);
            len = 3;
            i += 3;
            return true;
        }
        if ((c0 >> 3) == 0x1E && i + 3 < s.size()) {
            const auto c1 = static_cast<unsigned char>(s[i + 1]);
            const auto c2 = static_cast<unsigned char>(s[i + 2]);
            const auto c3 = static_cast<unsigned char>(s[i + 3]);
            if ((c1 & 0xC0) != 0x80 || (c2 & 0xC0) != 0x80 || (c3 & 0xC0) != 0x80) {
                return false;
            }
            cp = ((c0 & 0x07u) << 18) | ((c1 & 0x3Fu) << 12) | ((c2 & 0x3Fu) << 6) | (c3 & 0x3Fu);
            len = 4;
            i += 4;
            return true;
        }
        cp = c0;
        len = 1;
        ++i;
        return true;
    }

    static std::vector<std::string> split_pretokenize_chunks(const std::string& s) {
        std::vector<std::string> chunks;
        chunks.reserve(s.size() / 3 + 4);
        size_t i = 0;
        const size_t n = s.size();
        while (i < n) {
            const auto c = static_cast<unsigned char>(s[i]);
            if (c == '\r' || c == '\n') {
                const size_t start = i;
                while (i < n && (s[i] == '\r' || s[i] == '\n')) {
                    ++i;
                }
                chunks.push_back(s.substr(start, i - start));
                continue;
            }
            if (c >= '0' && c <= '9') {
                chunks.push_back(s.substr(i, 1));
                ++i;
                continue;
            }
            if (c == ' ' && i + 1 < n) {
                const auto nxt = static_cast<unsigned char>(s[i + 1]);
                if ((nxt >= 'A' && nxt <= 'Z') || (nxt >= 'a' && nxt <= 'z')) {
                    const size_t start = i;
                    i += 2;
                    while (i < n) {
                        const auto ch = static_cast<unsigned char>(s[i]);
                        if ((ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z')) {
                            ++i;
                        } else {
                            break;
                        }
                    }
                    chunks.push_back(s.substr(start, i - start));
                    continue;
                }
                if (nxt >= 0x80) {
                    const size_t start = i;
                    ++i;
                    uint32_t cp = 0;
                    size_t ulen = 0;
                    size_t count_cp = 0;
                    while (i < n && static_cast<unsigned char>(s[i]) >= 0x80 && count_cp < 8) {
                        if (!next_utf8(s, i, cp, ulen)) {
                            break;
                        }
                        ++count_cp;
                    }
                    chunks.push_back(s.substr(start, i - start));
                    continue;
                }
            }
            if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')) {
                const size_t start = i;
                ++i;
                while (i < n) {
                    const auto ch = static_cast<unsigned char>(s[i]);
                    if ((ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z')) {
                        ++i;
                    } else {
                        break;
                    }
                }
                chunks.push_back(s.substr(start, i - start));
                continue;
            }
            if (c == ' ' || c == '\t') {
                const size_t start = i;
                while (i < n && (s[i] == ' ' || s[i] == '\t')) {
                    ++i;
                }
                chunks.push_back(s.substr(start, i - start));
                continue;
            }
            if (c >= 0x80) {
                const size_t start = i;
                uint32_t cp = 0;
                size_t ulen = 0;
                size_t count_cp = 0;
                while (i < n && static_cast<unsigned char>(s[i]) >= 0x80 && count_cp < 8) {
                    if (!next_utf8(s, i, cp, ulen)) {
                        break;
                    }
                    ++count_cp;
                }
                chunks.push_back(s.substr(start, i - start));
                continue;
            }
            chunks.push_back(s.substr(i, 1));
            ++i;
        }
        return chunks;
    }

    void encode_plain_segment(const std::string& segment, std::vector<int32_t>& out_ids) {
        const auto chunks = split_pretokenize_chunks(segment);
        for (const auto& chunk : chunks) {
            const std::string encoded = byte_encode(chunk);
            const auto& pieces = bpe_cached(encoded);
            for (const auto& p : pieces) {
                auto it = token_to_id_.find(p);
                if (it != token_to_id_.end()) {
                    out_ids.push_back(it->second);
                } else {
                    size_t pos = 0;
                    uint32_t cp = 0;
                    size_t len = 0;
                    while (pos < p.size()) {
                        const size_t start = pos;
                        if (!next_utf8(p, pos, cp, len)) {
                            break;
                        }
                        auto sub_it = token_to_id_.find(p.substr(start, pos - start));
                        if (sub_it != token_to_id_.end()) {
                            out_ids.push_back(sub_it->second);
                        }
                    }
                }
            }
        }
    }

    const std::vector<std::string>& bpe_cached(const std::string& piece) {
        auto it = bpe_cache_.find(piece);
        if (it != bpe_cache_.end()) {
            return it->second;
        }
        if (bpe_cache_.size() > 16384) {
            bpe_cache_.clear();
        }
        auto computed = run_bpe(piece);
        auto [ins_it, _] = bpe_cache_.emplace(piece, std::move(computed));
        return ins_it->second;
    }

    std::vector<std::string> run_bpe(const std::string& piece) const {
        std::vector<std::string> symbols;
        symbols.reserve(piece.size());
        size_t pos = 0;
        uint32_t cp = 0;
        size_t len = 0;
        while (pos < piece.size()) {
            const size_t start = pos;
            if (!next_utf8(piece, pos, cp, len)) {
                break;
            }
            symbols.push_back(piece.substr(start, pos - start));
        }

        const int n0 = static_cast<int>(symbols.size());
        if (n0 <= 1) {
            return symbols;
        }

        std::vector<int> prev(static_cast<size_t>(n0));
        std::vector<int> next(static_cast<size_t>(n0));
        std::vector<uint8_t> alive(static_cast<size_t>(n0), 1);
        for (int i = 0; i < n0; ++i) {
            prev[static_cast<size_t>(i)] = i - 1;
            next[static_cast<size_t>(i)] = i + 1;
        }
        next[static_cast<size_t>(n0 - 1)] = -1;

        struct PairNode {
            int32_t rank;
            int left;
            bool operator>(const PairNode& other) const noexcept {
                if (rank != other.rank) {
                    return rank > other.rank;
                }
                return left > other.left;
            }
        };
        std::priority_queue<PairNode, std::vector<PairNode>, std::greater<PairNode>> pq;

        auto push_pair = [&](int left) {
            if (left < 0 || !alive[static_cast<size_t>(left)]) {
                return;
            }
            const int right = next[static_cast<size_t>(left)];
            if (right < 0 || !alive[static_cast<size_t>(right)]) {
                return;
            }
            auto it = merges_rank_.find(
                pair_key(symbols[static_cast<size_t>(left)], symbols[static_cast<size_t>(right)])
            );
            if (it != merges_rank_.end()) {
                pq.push(PairNode{it->second, left});
            }
        };

        for (int i = 0; i + 1 < n0; ++i) {
            push_pair(i);
        }

        while (!pq.empty()) {
            const PairNode top = pq.top();
            pq.pop();
            const int l = top.left;
            if (!alive[static_cast<size_t>(l)]) {
                continue;
            }
            const int r = next[static_cast<size_t>(l)];
            if (r < 0 || !alive[static_cast<size_t>(r)]) {
                continue;
            }
            auto it = merges_rank_.find(
                pair_key(symbols[static_cast<size_t>(l)], symbols[static_cast<size_t>(r)])
            );
            if (it == merges_rank_.end() || it->second != top.rank) {
                continue;
            }
            symbols[static_cast<size_t>(l)] += symbols[static_cast<size_t>(r)];
            alive[static_cast<size_t>(r)] = 0;
            next[static_cast<size_t>(l)] = next[static_cast<size_t>(r)];
            if (next[static_cast<size_t>(r)] >= 0) {
                prev[static_cast<size_t>(next[static_cast<size_t>(r)])] = l;
            }
            push_pair(l);
            if (prev[static_cast<size_t>(l)] >= 0) {
                push_pair(prev[static_cast<size_t>(l)]);
            }
        }

        std::vector<std::string> out;
        out.reserve(static_cast<size_t>(n0));
        for (int idx = 0; idx >= 0; idx = next[static_cast<size_t>(idx)]) {
            out.push_back(std::move(symbols[static_cast<size_t>(idx)]));
        }
        return out;
    }

    void init_byte_maps() {
        byte_encoder_.assign(256, 0);
        byte_decoder_.clear();
        auto is_printable = [](int b) noexcept {
            return (b >= '!' && b <= '~') || (b >= 161 && b <= 172) || (b >= 174 && b <= 255);
        };
        int extra = 0;
        for (int b = 0; b < 256; ++b) {
            const uint32_t cp = is_printable(b) ? static_cast<uint32_t>(b) : static_cast<uint32_t>(256 + extra++);
            byte_encoder_[static_cast<size_t>(b)] = cp;
            byte_decoder_[cp] = static_cast<uint8_t>(b);
        }
    }

    std::string byte_encode(const std::string& raw) const {
        std::string out;
        out.reserve(raw.size() * 2);
        for (unsigned char b : raw) {
            const uint32_t cp = byte_encoder_[b];
            if (cp < 0x80) {
                out.push_back(static_cast<char>(cp));
            } else if (cp < 0x800) {
                out.push_back(static_cast<char>((cp >> 6) | 0xC0u));
                out.push_back(static_cast<char>((cp & 0x3Fu) | 0x80u));
            } else {
                out.push_back(static_cast<char>((cp >> 12) | 0xE0u));
                out.push_back(static_cast<char>(((cp >> 6) & 0x3Fu) | 0x80u));
                out.push_back(static_cast<char>((cp & 0x3Fu) | 0x80u));
            }
        }
        return out;
    }

    std::string byte_decode(const std::string& text) const {
        std::string out;
        out.reserve(text.size());
        size_t i = 0;
        uint32_t cp = 0;
        size_t len = 0;
        while (i < text.size()) {
            if (!next_utf8(text, i, cp, len)) {
                break;
            }
            auto it = byte_decoder_.find(cp);
            if (it != byte_decoder_.end()) {
                out.push_back(static_cast<char>(it->second));
            }
        }
        return out;
    }

    std::vector<std::string> id_to_token_;
    std::unordered_map<std::string, int32_t> token_to_id_;
    std::unordered_map<std::string, int32_t> merges_rank_;
    std::vector<std::string> special_tokens_;
    std::vector<int32_t> special_ids_;
    std::unordered_set<int32_t> special_id_set_;
    std::vector<uint32_t> byte_encoder_;
    std::unordered_map<uint32_t, uint8_t> byte_decoder_;
    std::unordered_map<std::string, std::vector<std::string>> bpe_cache_;
    int32_t endoftext_id_ = 151643;
    int32_t im_end_id_ = 151645;
    int32_t think_id_ = 151667;
    int32_t think_end_id_ = 151668;
};

using KvLayerPair = std::pair<ncnn::Mat, ncnn::Mat>;

ncnn::Mat clone_kvcache_mat(const ncnn::Mat& src, ncnn::Allocator* allocator) {
    if (src.empty()) {
        return ncnn::Mat();
    }
    if (src.dims == 3 && src.w > 0) {
        const int capacity = static_cast<int>(src.cstep / static_cast<size_t>(src.w));
        ncnn::Mat dst(src.w, capacity, src.c, src.elemsize, src.elempack, allocator);
        dst.h = src.h;
        if (src.data != nullptr && dst.data != nullptr) {
            std::memcpy(
                dst.data,
                src.data,
                static_cast<size_t>(src.c) * src.cstep * src.elemsize
            );
        }
        return dst;
    }
    return src.clone(allocator);
}

struct FrozenProfileSnapshot {
    bool ready = false;
    std::unique_ptr<ncnn::UnlockedPoolAllocator> allocator;
    std::vector<KvLayerPair> kv_cache;
    int32_t position_id = 0;

    ~FrozenProfileSnapshot() {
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
    int32_t rope_head_dim = kQwenDefaultHeadDim;
    float rope_theta = kQwenDefaultRopeTheta;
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

    static ncnn::Mat make_causal_mask(int32_t past_len, int32_t seq_len) {
        ncnn::Mat mask(past_len + seq_len, seq_len);
        mask.fill(0.0f);
        if (seq_len > 1) {
            for (int32_t i = 0; i < seq_len; ++i) {
                float* row = mask.row(i);
                for (int32_t j = past_len + i + 1; j < past_len + seq_len; ++j) {
                    row[j] = -1.0e38f;
                }
            }
        }
        return mask;
    }

    bool run_decoder_pass(
        const ncnn::Mat& embeds,
        int32_t start_pos,
        std::vector<KvLayerPair>& kv_cache,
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
        ncnn::Mat mask = make_causal_mask(past_len, seq_len);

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
        prefix += system_prompt_for_profile(static_cast<uint32_t>(slot));
        prefix += "<|im_end|>\n<|im_start|>user\n";

        const std::vector<int32_t> tokens = tokenizer.encode(prefix);
        if (tokens.empty()) {
            return false;
        }
        auto alloc = std::make_unique<ncnn::UnlockedPoolAllocator>();
        alloc->set_size_compare_ratio(0.0f);
        const ncnn::Mat embeds = embed_lm_head.embed_tokens(tokens.data(), tokens.size());
        std::vector<KvLayerPair> kv;
        ncnn::Mat hidden;
        if (!run_decoder_pass(
                embeds,
                0,
                kv,
                alloc.get(),
                static_cast<int32_t>(tokens.size()) + 384,
                hidden
            )) {
            return false;
        }
        snap.allocator = std::move(alloc);
        snap.kv_cache = std::move(kv);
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
        const std::string decoder_param = dir + "/qwen3_decoder.ncnn.param";
        const std::string decoder_bin = dir + "/qwen3_decoder.ncnn.bin";
        const std::string embed_bin = dir + "/qwen3_embed_token.ncnn.bin";
        const std::string vocab_txt = dir + "/vocab.txt";
        const std::string merges_txt = dir + "/merges.txt";

        auto handle = std::make_unique<vf_slm_handle>();

        if (!handle->tokenizer.load(vocab_txt, merges_txt)) {
            voxflow_bridge::set_last_error("failed to load Qwen3 BPE vocab.txt/merges.txt from " + dir);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        if (!handle->embed_lm_head.load(embed_bin, kQwenVocabSize, kQwenHiddenDim)) {
            voxflow_bridge::set_last_error("failed to mmap Qwen3 BF16 embedding weights: " + embed_bin);
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        handle->decoder_net.opt.lightmode = true;
        const int32_t big_cores = std::max<int32_t>(1, ncnn::get_physical_big_cpu_count());
        handle->decoder_net.opt.num_threads =
            (config->opt.num_threads > 0) ? config->opt.num_threads : std::min<int32_t>(big_cores, 8);
        handle->decoder_net.opt.use_vulkan_compute = false;
        handle->decoder_net.opt.use_fp16_arithmetic = false;

        if (handle->decoder_net.load_param(decoder_param.c_str()) != 0) {
            voxflow_bridge::set_last_error("failed to load Qwen3 decoder param: " + decoder_param);
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        if (handle->decoder_net.load_model(decoder_bin.c_str()) != 0) {
            voxflow_bridge::set_last_error("failed to load Qwen3 decoder bin: " + decoder_bin);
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

        const auto t_start = std::chrono::steady_clock::now();
        const uint32_t slot = (profile_tag <= VF_SLM_PROFILE_SELECTED_TEXT_COMMAND)
                                  ? profile_tag
                                  : VF_SLM_PROFILE_PROSE_DOCUMENT;

        if (!handle->ensure_frozen_profile(slot)) {
            voxflow_bridge::set_last_error("failed to initialize frozen Qwen3 KV snapshot");
            return VF_NCNN_ERR_INFERENCE;
        }

        const FrozenProfileSnapshot& frozen = handle->frozen_profiles[slot];
        ncnn::UnlockedPoolAllocator working_kv_pool;
        working_kv_pool.set_size_compare_ratio(0.0f);
        std::vector<KvLayerPair> working_kv;
        working_kv.reserve(frozen.kv_cache.size());
        for (const auto& pair : frozen.kv_cache) {
            working_kv.emplace_back(
                clone_kvcache_mat(pair.first, &working_kv_pool),
                clone_kvcache_mat(pair.second, &working_kv_pool)
            );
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
                &working_kv_pool,
                total_hint,
                prefill_hidden
            )) {
            voxflow_bridge::set_last_error("Qwen3 user-turn prefill failed");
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

            if (cur_token == handle->tokenizer.think_id()) {
                in_thinking = true;
            } else if (cur_token == handle->tokenizer.think_end_id()) {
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
                    &working_kv_pool,
                    total_hint,
                    step_hidden
                )) {
                voxflow_bridge::set_last_error("Qwen3 autoregressive decode step failed");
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
