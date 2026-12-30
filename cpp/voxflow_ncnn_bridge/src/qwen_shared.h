#ifndef VOXFLOW_NCNN_QWEN_SHARED_H_
#define VOXFLOW_NCNN_QWEN_SHARED_H_

#include <algorithm>
#include <array>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <limits>
#include <map>
#include <queue>
#include <sstream>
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

namespace voxflow_qwen {

constexpr uint32_t kNcnnBf16Tag = 0x01348B83u;
constexpr uint32_t kNcnnFp16Tag = 0x01306B47u;

inline const std::array<const char*, 26> kDefaultQwenSpecialTokens = {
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

struct JsonValue {
    enum class Kind { Null, Bool, Number, String, Array, Object };
    Kind kind = Kind::Null;
    bool bool_val = false;
    double num_val = 0.0;
    std::string str_val;
    std::vector<JsonValue> arr_val;
    std::map<std::string, JsonValue> obj_val;

    const JsonValue* get(const char* key) const noexcept {
        if (kind != Kind::Object || key == nullptr) {
            return nullptr;
        }
        auto it = obj_val.find(key);
        return (it != obj_val.end()) ? &it->second : nullptr;
    }

    std::string get_string(const char* key, const std::string& fallback = "") const {
        const JsonValue* v = get(key);
        return (v != nullptr && v->kind == Kind::String) ? v->str_val : fallback;
    }

    int32_t get_i32(const char* key, int32_t fallback) const noexcept {
        const JsonValue* v = get(key);
        return (v != nullptr && v->kind == Kind::Number) ? static_cast<int32_t>(std::llround(v->num_val)) : fallback;
    }

    float get_f32(const char* key, float fallback) const noexcept {
        const JsonValue* v = get(key);
        return (v != nullptr && v->kind == Kind::Number) ? static_cast<float>(v->num_val) : fallback;
    }
};

class JsonParser {
public:
    explicit JsonParser(const std::string& src) : src_(src) {}

    bool parse(JsonValue& out) {
        skip_ws();
        if (!parse_value(out)) {
            return false;
        }
        skip_ws();
        return pos_ == src_.size();
    }

private:
    void skip_ws() noexcept {
        while (pos_ < src_.size()) {
            const unsigned char c = static_cast<unsigned char>(src_[pos_]);
            if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
                ++pos_;
            } else if (pos_ == 0 && pos_ + 2 < src_.size() &&
                       static_cast<unsigned char>(src_[0]) == 0xEF &&
                       static_cast<unsigned char>(src_[1]) == 0xBB &&
                       static_cast<unsigned char>(src_[2]) == 0xBF) {
                pos_ += 3;
            } else {
                break;
            }
        }
    }

    static void append_utf8(std::string& dst, uint32_t cp) {
        if (cp < 0x80u) {
            dst.push_back(static_cast<char>(cp));
        } else if (cp < 0x800u) {
            dst.push_back(static_cast<char>((cp >> 6) | 0xC0u));
            dst.push_back(static_cast<char>((cp & 0x3Fu) | 0x80u));
        } else if (cp < 0x10000u) {
            dst.push_back(static_cast<char>((cp >> 12) | 0xE0u));
            dst.push_back(static_cast<char>(((cp >> 6) & 0x3Fu) | 0x80u));
            dst.push_back(static_cast<char>((cp & 0x3Fu) | 0x80u));
        } else {
            dst.push_back(static_cast<char>((cp >> 18) | 0xF0u));
            dst.push_back(static_cast<char>(((cp >> 12) & 0x3Fu) | 0x80u));
            dst.push_back(static_cast<char>(((cp >> 6) & 0x3Fu) | 0x80u));
            dst.push_back(static_cast<char>((cp & 0x3Fu) | 0x80u));
        }
    }

    bool parse_hex4(uint32_t& out) noexcept {
        if (pos_ + 4 > src_.size()) {
            return false;
        }
        uint32_t val = 0;
        for (int i = 0; i < 4; ++i) {
            const char c = src_[pos_++];
            val <<= 4;
            if (c >= '0' && c <= '9') {
                val |= static_cast<uint32_t>(c - '0');
            } else if (c >= 'a' && c <= 'f') {
                val |= static_cast<uint32_t>(c - 'a' + 10);
            } else if (c >= 'A' && c <= 'F') {
                val |= static_cast<uint32_t>(c - 'A' + 10);
            } else {
                return false;
            }
        }
        out = val;
        return true;
    }

    bool parse_string(std::string& out) {
        if (pos_ >= src_.size() || src_[pos_] != '"') {
            return false;
        }
        ++pos_;
        out.clear();
        while (pos_ < src_.size()) {
            const char c = src_[pos_++];
            if (c == '"') {
                return true;
            }
            if (c == '\\') {
                if (pos_ >= src_.size()) {
                    return false;
                }
                const char esc = src_[pos_++];
                switch (esc) {
                    case '"': out.push_back('"'); break;
                    case '\\': out.push_back('\\'); break;
                    case '/': out.push_back('/'); break;
                    case 'b': out.push_back('\b'); break;
                    case 'f': out.push_back('\f'); break;
                    case 'n': out.push_back('\n'); break;
                    case 'r': out.push_back('\r'); break;
                    case 't': out.push_back('\t'); break;
                    case 'u': {
                        uint32_t u1 = 0;
                        if (!parse_hex4(u1)) {
                            return false;
                        }
                        if (u1 >= 0xD800u && u1 <= 0xDBFFu && pos_ + 2 <= src_.size() &&
                            src_[pos_] == '\\' && src_[pos_ + 1] == 'u') {
                            pos_ += 2;
                            uint32_t u2 = 0;
                            if (!parse_hex4(u2) || u2 < 0xDC00u || u2 > 0xDFFFu) {
                                return false;
                            }
                            const uint32_t cp = 0x10000u + (((u1 - 0xD800u) << 10) | (u2 - 0xDC00u));
                            append_utf8(out, cp);
                        } else {
                            append_utf8(out, u1);
                        }
                        break;
                    }
                    default:
                        return false;
                }
            } else {
                out.push_back(c);
            }
        }
        return false;
    }

    bool parse_value(JsonValue& out) {
        skip_ws();
        if (pos_ >= src_.size()) {
            return false;
        }
        const char c = src_[pos_];
        if (c == '"') {
            out = JsonValue{};
            out.kind = JsonValue::Kind::String;
            return parse_string(out.str_val);
        }
        if (c == '{') {
            ++pos_;
            out = JsonValue{};
            out.kind = JsonValue::Kind::Object;
            skip_ws();
            if (pos_ < src_.size() && src_[pos_] == '}') {
                ++pos_;
                return true;
            }
            while (pos_ < src_.size()) {
                skip_ws();
                std::string key;
                if (!parse_string(key)) {
                    return false;
                }
                skip_ws();
                if (pos_ >= src_.size() || src_[pos_] != ':') {
                    return false;
                }
                ++pos_;
                JsonValue val;
                if (!parse_value(val)) {
                    return false;
                }
                out.obj_val[std::move(key)] = std::move(val);
                skip_ws();
                if (pos_ < src_.size() && src_[pos_] == ',') {
                    ++pos_;
                    continue;
                }
                if (pos_ < src_.size() && src_[pos_] == '}') {
                    ++pos_;
                    return true;
                }
                return false;
            }
            return false;
        }
        if (c == '[') {
            ++pos_;
            out = JsonValue{};
            out.kind = JsonValue::Kind::Array;
            skip_ws();
            if (pos_ < src_.size() && src_[pos_] == ']') {
                ++pos_;
                return true;
            }
            while (pos_ < src_.size()) {
                JsonValue elem;
                if (!parse_value(elem)) {
                    return false;
                }
                out.arr_val.push_back(std::move(elem));
                skip_ws();
                if (pos_ < src_.size() && src_[pos_] == ',') {
                    ++pos_;
                    continue;
                }
                if (pos_ < src_.size() && src_[pos_] == ']') {
                    ++pos_;
                    return true;
                }
                return false;
            }
            return false;
        }
        if (src_.compare(pos_, 4, "true") == 0) {
            pos_ += 4;
            out = JsonValue{};
            out.kind = JsonValue::Kind::Bool;
            out.bool_val = true;
            return true;
        }
        if (src_.compare(pos_, 5, "false") == 0) {
            pos_ += 5;
            out = JsonValue{};
            out.kind = JsonValue::Kind::Bool;
            out.bool_val = false;
            return true;
        }
        if (src_.compare(pos_, 4, "null") == 0) {
            pos_ += 4;
            out = JsonValue{};
            out.kind = JsonValue::Kind::Null;
            return true;
        }
        if (c == '-' || (c >= '0' && c <= '9')) {
            const char* start_ptr = src_.c_str() + pos_;
            char* end_ptr = nullptr;
            const double val = std::strtod(start_ptr, &end_ptr);
            if (end_ptr == start_ptr) {
                return false;
            }
            pos_ += static_cast<size_t>(end_ptr - start_ptr);
            out = JsonValue{};
            out.kind = JsonValue::Kind::Number;
            out.num_val = val;
            return true;
        }
        return false;
    }

    const std::string& src_;
    size_t pos_ = 0;
};

inline bool parse_json_file(const std::string& path, JsonValue& out) {
    std::ifstream ifs(path, std::ios::binary);
    if (!ifs.is_open()) {
        return false;
    }
    std::string content((std::istreambuf_iterator<char>(ifs)), std::istreambuf_iterator<char>());
    JsonParser parser(content);
    return parser.parse(out) && out.kind == JsonValue::Kind::Object;
}

inline bool parse_embed_param_dims(
    const std::string& param_path,
    int32_t& out_hidden_dim,
    int32_t& out_vocab_size
) {
    std::ifstream ifs(param_path);
    if (!ifs.is_open()) {
        return false;
    }
    std::string line;
    while (std::getline(ifs, line)) {
        std::istringstream iss(line);
        std::string layer_type;
        if (!(iss >> layer_type) || layer_type != "Embed") {
            continue;
        }
        std::string layer_name;
        int bottom_cnt = 0;
        int top_cnt = 0;
        if (!(iss >> layer_name >> bottom_cnt >> top_cnt)) {
            continue;
        }
        for (int i = 0; i < bottom_cnt + top_cnt; ++i) {
            std::string blob;
            iss >> blob;
        }
        int32_t hidden = 0;
        int32_t vocab = 0;
        std::string kv;
        while (iss >> kv) {
            const size_t eq = kv.find('=');
            if (eq == std::string::npos) {
                continue;
            }
            const std::string k = kv.substr(0, eq);
            const std::string v = kv.substr(eq + 1);
            if (k == "0") {
                hidden = static_cast<int32_t>(std::strtol(v.c_str(), nullptr, 10));
            } else if (k == "1") {
                vocab = static_cast<int32_t>(std::strtol(v.c_str(), nullptr, 10));
            }
        }
        if (hidden > 0 && vocab > 0) {
            out_hidden_dim = hidden;
            out_vocab_size = vocab;
            return true;
        }
    }
    return false;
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
        if (vocab_size <= 0 || hidden_dim <= 0 || !mapped_.open_path(bin_path)) {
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

    int32_t vocab_size() const noexcept { return vocab_size_; }
    int32_t hidden_dim() const noexcept { return hidden_dim_; }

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
        if (n >= 4 &&
            generated[n - 1] == generated[n - 2] &&
            generated[n - 1] == generated[n - 3] &&
            generated[n - 1] == generated[n - 4]) {
            cycle_ban[cycle_ban_count++] = generated[n - 1];
        }
        if (n >= 6 &&
            generated[n - 1] == generated[n - 3] &&
            generated[n - 1] == generated[n - 5] &&
            generated[n - 2] == generated[n - 4] &&
            generated[n - 2] == generated[n - 6]) {
            cycle_ban[cycle_ban_count++] = generated[n - 2];
        }
        for (size_t cycle_len = 3; cycle_len <= 16 && n >= 2 * cycle_len && cycle_ban_count < cycle_ban.size(); ++cycle_len) {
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
    bool load(
        const std::string& vocab_path,
        const std::string& merges_path,
        const std::vector<std::string>& additional_special_tokens = {},
        const std::string& eos_token = "<|im_end|>",
        const std::vector<int32_t>& extra_eos_ids = {},
        int32_t special_id_begin = -1
    ) {
        std::ifstream vfs(vocab_path, std::ios::binary);
        if (!vfs.is_open()) {
            return false;
        }
        id_to_token_.clear();
        id_to_token_.reserve(250000);
        token_to_id_.clear();
        token_to_id_.reserve(500000);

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
        merges_rank_.reserve(260000);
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
        eos_id_set_.clear();
        endoftext_id_ = -1;
        im_start_id_ = -1;
        im_end_id_ = -1;
        think_id_ = -1;
        think_end_id_ = -1;
        special_id_begin_ = special_id_begin;

        auto register_special = [&](const std::string& tok, bool append_if_missing) {
            if (tok.empty()) {
                return;
            }
            int32_t id = -1;
            auto it = token_to_id_.find(tok);
            if (it != token_to_id_.end()) {
                id = it->second;
            } else if (append_if_missing) {
                id = static_cast<int32_t>(id_to_token_.size());
                id_to_token_.push_back(tok);
                token_to_id_.emplace(tok, id);
            } else {
                return;
            }
            if (special_id_set_.insert(id).second) {
                special_tokens_.push_back(tok);
                special_ids_.push_back(id);
            }
        };

        if (!additional_special_tokens.empty()) {
            for (const auto& tok : additional_special_tokens) {
                register_special(tok, true);
            }
            for (const char* raw_tok : kDefaultQwenSpecialTokens) {
                register_special(std::string(raw_tok), false);
            }
        } else {
            for (const char* raw_tok : kDefaultQwenSpecialTokens) {
                register_special(std::string(raw_tok), true);
            }
        }

        endoftext_id_ = find_token_id("<|endoftext|>");
        im_start_id_ = find_token_id("<|im_start|>");
        im_end_id_ = find_token_id("<|im_end|>");
        think_id_ = find_token_id("<think>");
        think_end_id_ = find_token_id("</think>");

        if (!eos_token.empty()) {
            const int32_t eid = find_token_id(eos_token);
            if (eid >= 0) {
                eos_id_set_.insert(eid);
            }
        }
        if (im_end_id_ >= 0) {
            eos_id_set_.insert(im_end_id_);
        }
        if (endoftext_id_ >= 0) {
            eos_id_set_.insert(endoftext_id_);
        }
        for (int32_t eid : extra_eos_ids) {
            if (eid >= 0) {
                eos_id_set_.insert(eid);
            }
        }

        init_byte_maps();
        return true;
    }

    int32_t find_token_id(const std::string& token) const noexcept {
        auto it = token_to_id_.find(token);
        return (it != token_to_id_.end()) ? it->second : -1;
    }

    bool is_eos(int32_t id) const noexcept {
        return eos_id_set_.count(id) != 0;
    }

    int32_t think_id() const noexcept { return think_id_; }
    int32_t think_end_id() const noexcept { return think_end_id_; }
    int32_t im_start_id() const noexcept { return im_start_id_; }
    int32_t im_end_id() const noexcept { return im_end_id_; }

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
            if (special_id_set_.count(id) != 0 || (special_id_begin_ >= 0 && id >= special_id_begin_)) {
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
    std::unordered_set<int32_t> eos_id_set_;
    std::vector<uint32_t> byte_encoder_;
    std::unordered_map<uint32_t, uint8_t> byte_decoder_;
    std::unordered_map<std::string, std::vector<std::string>> bpe_cache_;
    int32_t endoftext_id_ = -1;
    int32_t im_start_id_ = -1;
    int32_t im_end_id_ = -1;
    int32_t think_id_ = -1;
    int32_t think_end_id_ = -1;
    int32_t special_id_begin_ = -1;
};

using KvLayerPair = std::pair<ncnn::Mat, ncnn::Mat>;

inline ncnn::Mat clone_kvcache_mat(const ncnn::Mat& src, ncnn::Allocator* allocator) {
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

inline ncnn::Mat make_causal_mask(int32_t past_len, int32_t seq_len) {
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

}

#endif
