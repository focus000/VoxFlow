#ifndef VOXFLOW_NCNN_BRIDGE_WQ801_REPAIR_QUANTIZER_H_
#define VOXFLOW_NCNN_BRIDGE_WQ801_REPAIR_QUANTIZER_H_

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <sstream>
#include <string>
#include <utility>
#include <vector>

namespace voxflow_wq801 {

struct ScopedFile {
    std::FILE* fp = nullptr;
    ScopedFile(const char* path, const char* mode) : fp(std::fopen(path, mode)) {}
    ~ScopedFile() {
        if (fp != nullptr) {
            std::fclose(fp);
        }
    }
    ScopedFile(const ScopedFile&) = delete;
    ScopedFile& operator=(const ScopedFile&) = delete;
};

inline size_t align4_bytes(size_t n) {
    return (n + 3u) & ~static_cast<size_t>(3u);
}

inline float bf16_to_fp32(uint16_t bits16) {
    const uint32_t bits32 = static_cast<uint32_t>(bits16) << 16;
    float out = 0.0f;
    std::memcpy(&out, &bits32, sizeof(float));
    return out;
}

// Tencent/ncnn tools/modelwriter.h:692 uses signed 32-bit `int p0 = ftell(bp)` when aligning weight
// blocks, inserting one spurious 0x00 byte past 2 GiB (offset 2164644448 in upstream ncnn_modelzoo
// qwen3_asr_1.7b/qwen3_asr_decoder.ncnn.bin) that shifts gemm_152's BF16 tag 0x01348B83 -> 0x348B8300.
inline bool quantize_bf16_decoder_to_wq801_files(
    const char* in_param_path,
    const char* in_bf16_bin_path,
    const char* out_param_path,
    const char* out_wq801_bin_path,
    std::string* out_error
) {
    auto fail = [&](std::string msg) -> bool {
        if (out_error != nullptr) {
            *out_error = std::move(msg);
        }
        return false;
    };

    if (in_param_path == nullptr || in_bf16_bin_path == nullptr ||
        out_param_path == nullptr || out_wq801_bin_path == nullptr) {
        return fail("quantize_bf16_decoder_to_wq801_files received null path");
    }

    std::ifstream pf(in_param_path);
    ScopedFile bf(in_bf16_bin_path, "rb");
    std::ofstream opf(out_param_path, std::ios::binary | std::ios::trunc);
    ScopedFile obf(out_wq801_bin_path, "wb");
    if (!pf.is_open() || bf.fp == nullptr || !opf.is_open() || obf.fp == nullptr) {
        return fail("failed opening BF16 input or WQ801 output files");
    }

    constexpr uint32_t kBf16Tag = 0x01348B83u;
    std::string line;
    int line_no = 0;
    while (std::getline(pf, line)) {
        if (!line.empty() && line.back() == '\r') {
            line.pop_back();
        }
        ++line_no;
        if (line_no <= 2 || line.empty()) {
            opf << line << '\n';
            continue;
        }
        std::istringstream iss(line);
        std::vector<std::string> toks;
        std::string tok;
        while (iss >> tok) {
            toks.push_back(std::move(tok));
        }
        if (toks.size() < 4) {
            opf << line << '\n';
            continue;
        }

        const std::string& ltype = toks[0];
        const int in_cnt = std::stoi(toks[2]);
        const int out_cnt = std::stoi(toks[3]);
        int c_b = 0;
        int c_c = 0;
        int n_rows = 0;
        int k_cols = 0;
        int bcast_c = 0;
        int quant_term = 0;
        int rms_c = 0;
        int rms_affine = 1;

        const size_t attr_start = 4u + static_cast<size_t>(std::max(0, in_cnt)) +
                                  static_cast<size_t>(std::max(0, out_cnt));
        for (size_t i = attr_start; i < toks.size(); ++i) {
            const size_t eq = toks[i].find('=');
            if (eq != std::string::npos && toks[i][0] != '-') {
                const int key = std::stoi(toks[i].substr(0, eq));
                const int val = std::stoi(toks[i].substr(eq + 1));
                if (ltype == "RMSNorm") {
                    if (key == 0) {
                        rms_c = val;
                    } else if (key == 2) {
                        rms_affine = val;
                    }
                } else if (ltype == "Gemm") {
                    if (key == 5) {
                        c_b = val;
                    } else if (key == 6) {
                        c_c = val;
                    } else if (key == 8) {
                        n_rows = val;
                    } else if (key == 9) {
                        k_cols = val;
                    } else if (key == 10) {
                        bcast_c = val;
                    } else if (key == 18) {
                        quant_term = val;
                    }
                }
            }
        }

        if (ltype == "RMSNorm" && rms_affine == 1 && rms_c > 0) {
            std::vector<float> gamma(static_cast<size_t>(rms_c));
            if (std::fread(gamma.data(), sizeof(float), static_cast<size_t>(rms_c), bf.fp) !=
                static_cast<size_t>(rms_c)) {
                return fail("short read on RMSNorm " + toks[1]);
            }
            for (float v : gamma) {
                if (!std::isfinite(v)) {
                    return fail("non-finite RMSNorm gamma in " + toks[1]);
                }
            }
            if (std::fwrite(gamma.data(), sizeof(float), gamma.size(), obf.fp) != gamma.size()) {
                return fail("short write on RMSNorm " + toks[1]);
            }
            opf << line << '\n';
        } else if (ltype == "Gemm" && c_b == 1 && n_rows > 0 && k_cols > 0 && quant_term == 0) {
            uint8_t tb[4] = {0, 0, 0, 0};
            if (std::fread(tb, 1, 4, bf.fp) != 4) {
                return fail("EOF reading BF16 tag on " + toks[1]);
            }
            uint32_t tag = static_cast<uint32_t>(tb[0]) |
                           (static_cast<uint32_t>(tb[1]) << 8) |
                           (static_cast<uint32_t>(tb[2]) << 16) |
                           (static_cast<uint32_t>(tb[3]) << 24);
            if (tag == 0x348B8300u) {
                uint8_t hi = 0;
                if (std::fread(&hi, 1, 1, bf.fp) == 1 && hi == 0x01u) {
                    tag = kBf16Tag;
                }
            }
            if (tag != kBf16Tag) {
                return fail("unexpected Gemm weight tag on " + toks[1]);
            }

            const size_t elem_count = static_cast<size_t>(n_rows) * static_cast<size_t>(k_cols);
            const size_t aligned_bf16_bytes = align4_bytes(elem_count * sizeof(uint16_t));
            std::vector<uint16_t> bf16_buf(aligned_bf16_bytes / sizeof(uint16_t), 0);
            if (std::fread(bf16_buf.data(), 1, aligned_bf16_bytes, bf.fp) != aligned_bf16_bytes) {
                return fail("short read on BF16 Gemm " + toks[1]);
            }

            const size_t aligned_int8_bytes = align4_bytes(elem_count);
            std::vector<int8_t> q_weights(aligned_int8_bytes, 0);
            constexpr int kBlockSize = 64;
            const int block_count = (k_cols + kBlockSize - 1) / kBlockSize;
            std::vector<float> scales(
                static_cast<size_t>(n_rows) * static_cast<size_t>(block_count),
                1.0f
            );

            for (int r = 0; r < n_rows; ++r) {
                const uint16_t* src_row =
                    bf16_buf.data() + static_cast<size_t>(r) * static_cast<size_t>(k_cols);
                int8_t* dst_row =
                    q_weights.data() + static_cast<size_t>(r) * static_cast<size_t>(k_cols);
                float* scale_row =
                    scales.data() + static_cast<size_t>(r) * static_cast<size_t>(block_count);
                for (int g = 0; g < block_count; ++g) {
                    const int k0 = g * kBlockSize;
                    const int max_kk = std::min(kBlockSize, k_cols - k0);
                    float absmax = 0.0f;
                    for (int kk = 0; kk < max_kk; ++kk) {
                        const float v = bf16_to_fp32(src_row[k0 + kk]);
                        if (!std::isfinite(v)) {
                            return fail("non-finite BF16 weight in " + toks[1]);
                        }
                        const float av = std::fabs(v);
                        if (av > absmax) {
                            absmax = av;
                        }
                    }
                    if (absmax == 0.0f) {
                        scale_row[g] = 1.0f;
                        std::memset(dst_row + k0, 0, static_cast<size_t>(max_kk));
                    } else {
                        const float sc = 127.0f / absmax;
                        scale_row[g] = sc;
                        for (int kk = 0; kk < max_kk; ++kk) {
                            const float v = bf16_to_fp32(src_row[k0 + kk]);
                            int q = static_cast<int>(std::round(v * sc));
                            q = std::max(-127, std::min(127, q));
                            dst_row[k0 + kk] = static_cast<int8_t>(q);
                        }
                    }
                }
            }

            if (c_c == 1 && bcast_c != -1) {
                return fail("unsupported bias C in WQ801 converter on " + toks[1]);
            }
            if (std::fwrite(q_weights.data(), 1, aligned_int8_bytes, obf.fp) != aligned_int8_bytes ||
                std::fwrite(scales.data(), sizeof(float), scales.size(), obf.fp) != scales.size()) {
                return fail("short write on WQ801 Gemm " + toks[1]);
            }
            opf << line << " 18=801\n";
        } else {
            opf << line << '\n';
        }
    }

    uint8_t trailing = 0;
    if (std::fread(&trailing, 1, 1, bf.fp) != 0) {
        return fail("unexpected trailing unconsumed bytes in BF16 decoder bin");
    }
    opf.flush();
    std::fflush(obf.fp);
    if (!opf.good() || std::ferror(obf.fp) != 0) {
        return fail("I/O error flushing WQ801 output files");
    }
    return true;
}

}

#endif
