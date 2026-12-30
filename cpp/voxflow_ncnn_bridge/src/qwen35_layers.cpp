// Copyright 2026 Tencent
// SPDX-License-Identifier: BSD-3-Clause

#include "qwen35_layers.h"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <memory>
#include <vector>

#if defined(__APPLE__)
#include <dispatch/dispatch.h>
#endif

#if defined(__ARM_NEON)
#include <arm_neon.h>
#endif

#if defined(_OPENMP)
#include <omp.h>
#endif

#include "layer.h"
#include "mat.h"

namespace {

inline float sigmoidf_fast(float x) noexcept {
    return 1.0f / (1.0f + std::exp(-x));
}

inline float softplusf_fast(float x) noexcept {
    if (x > 20.0f) {
        return x;
    }
    if (x < -20.0f) {
        return std::exp(x);
    }
    return std::log(1.0f + std::exp(x));
}

void l2norm_rows(const float* x, float* out, int n, int dim, float eps) noexcept {
    for (int i = 0; i < n; ++i) {
        const float* row_in = x + static_cast<size_t>(i) * static_cast<size_t>(dim);
        float* row_out = out + static_cast<size_t>(i) * static_cast<size_t>(dim);
        float sum = 0.0f;
#if defined(__ARM_NEON)
        float32x4_t acc = vdupq_n_f32(0.0f);
        int j = 0;
        for (; j + 3 < dim; j += 4) {
            const float32x4_t v = vld1q_f32(row_in + j);
            acc = vfmaq_f32(acc, v, v);
        }
        sum = vaddvq_f32(acc);
        for (; j < dim; ++j) {
            sum += row_in[j] * row_in[j];
        }
#else
        for (int j = 0; j < dim; ++j) {
            sum += row_in[j] * row_in[j];
        }
#endif
        const float inv_norm = 1.0f / std::sqrt(sum + eps);
#if defined(__ARM_NEON)
        const float32x4_t inv_v = vdupq_n_f32(inv_norm);
        int k = 0;
        for (; k + 3 < dim; k += 4) {
            vst1q_f32(row_out + k, vmulq_f32(vld1q_f32(row_in + k), inv_v));
        }
        for (; k < dim; ++k) {
            row_out[k] = row_in[k] * inv_norm;
        }
#else
        for (int k = 0; k < dim; ++k) {
            row_out[k] = row_in[k] * inv_norm;
        }
#endif
    }
}

void gdr_head_sequence(
    const float* q_head,
    const float* k_head,
    const float* v_head,
    const float* g_head,
    const float* beta_head,
    float* out_head,
    float* state,
    int seq_len,
    int k_head_dim,
    int v_head_dim,
    float scale
) noexcept {
    std::vector<float> kv_mem(static_cast<size_t>(v_head_dim), 0.0f);
    std::vector<float> delta(static_cast<size_t>(v_head_dim), 0.0f);

    for (int t = 0; t < seq_len; ++t) {
        const float* q_t = q_head + static_cast<size_t>(t) * static_cast<size_t>(k_head_dim);
        const float* k_t = k_head + static_cast<size_t>(t) * static_cast<size_t>(k_head_dim);
        const float* v_t = v_head + static_cast<size_t>(t) * static_cast<size_t>(v_head_dim);
        float* out_t = out_head + static_cast<size_t>(t) * static_cast<size_t>(v_head_dim);

        const float g_t_exp = std::exp(g_head[t]);
        const float beta_t = beta_head[t];

        std::memset(kv_mem.data(), 0, static_cast<size_t>(v_head_dim) * sizeof(float));

        for (int dk = 0; dk < k_head_dim; ++dk) {
            float* s_row = state + static_cast<size_t>(dk) * static_cast<size_t>(v_head_dim);
            const float k_val = k_t[dk];
#if defined(__ARM_NEON)
            const float32x4_t g_v = vdupq_n_f32(g_t_exp);
            const float32x4_t k_v = vdupq_n_f32(k_val);
            int dv = 0;
            for (; dv + 3 < v_head_dim; dv += 4) {
                const float32x4_t sv = vmulq_f32(vld1q_f32(s_row + dv), g_v);
                vst1q_f32(s_row + dv, sv);
                const float32x4_t mv = vfmaq_f32(vld1q_f32(kv_mem.data() + dv), sv, k_v);
                vst1q_f32(kv_mem.data() + dv, mv);
            }
            for (; dv < v_head_dim; ++dv) {
                const float s = s_row[dv] * g_t_exp;
                s_row[dv] = s;
                kv_mem[static_cast<size_t>(dv)] += s * k_val;
            }
#else
            for (int dv = 0; dv < v_head_dim; ++dv) {
                const float s = s_row[dv] * g_t_exp;
                s_row[dv] = s;
                kv_mem[static_cast<size_t>(dv)] += s * k_val;
            }
#endif
        }

        for (int dv = 0; dv < v_head_dim; ++dv) {
            delta[static_cast<size_t>(dv)] = (v_t[dv] - kv_mem[static_cast<size_t>(dv)]) * beta_t;
            out_t[dv] = 0.0f;
        }

        for (int dk = 0; dk < k_head_dim; ++dk) {
            float* s_row = state + static_cast<size_t>(dk) * static_cast<size_t>(v_head_dim);
            const float k_val = k_t[dk];
            const float q_scaled = q_t[dk] * scale;
#if defined(__ARM_NEON)
            const float32x4_t k_v = vdupq_n_f32(k_val);
            const float32x4_t q_v = vdupq_n_f32(q_scaled);
            int dv = 0;
            for (; dv + 3 < v_head_dim; dv += 4) {
                const float32x4_t dv_vec = vld1q_f32(delta.data() + dv);
                const float32x4_t sv = vfmaq_f32(vld1q_f32(s_row + dv), dv_vec, k_v);
                vst1q_f32(s_row + dv, sv);
                const float32x4_t ov = vfmaq_f32(vld1q_f32(out_t + dv), sv, q_v);
                vst1q_f32(out_t + dv, ov);
            }
            for (; dv < v_head_dim; ++dv) {
                const float s = s_row[dv] + k_val * delta[static_cast<size_t>(dv)];
                s_row[dv] = s;
                out_t[dv] += s * q_scaled;
            }
#else
            for (int dv = 0; dv < v_head_dim; ++dv) {
                const float s = s_row[dv] + k_val * delta[static_cast<size_t>(dv)];
                s_row[dv] = s;
                out_t[dv] += s * q_scaled;
            }
#endif
        }
    }
}

class ShortConvLayer final : public ncnn::Layer {
public:
    ShortConvLayer() {
        one_blob_only = false;
        support_inplace = false;
    }

    int forward(
        const std::vector<ncnn::Mat>& bottom_blobs,
        std::vector<ncnn::Mat>& top_blobs,
        const ncnn::Option& opt
    ) const override {
        if (bottom_blobs.size() < 2 || top_blobs.empty()) {
            return -100;
        }

        const ncnn::Mat& weight_mat = bottom_blobs[0];
        const ncnn::Mat& mixed_qkv = bottom_blobs[1];
        const ncnn::Mat& conv_state = bottom_blobs.size() > 2 ? bottom_blobs[2] : ncnn::Mat();

        const int groups = weight_mat.c;
        const int kernel_size = weight_mat.w;
        const bool channel_major = mixed_qkv.dims != 1 && mixed_qkv.h == groups && mixed_qkv.w != groups;
        const int seq_len = mixed_qkv.dims == 1 ? 1 : (channel_major ? mixed_qkv.w : mixed_qkv.h);

        if (kernel_size <= 0 || groups <= 0 || seq_len <= 0 ||
            weight_mat.dims != 3 || weight_mat.h != 1 ||
            (mixed_qkv.dims != 1 && mixed_qkv.dims != 2 && mixed_qkv.dims != 3) ||
            (mixed_qkv.dims == 1 && mixed_qkv.w != groups) ||
            (mixed_qkv.dims != 1 && mixed_qkv.w != groups &&
             (mixed_qkv.h != groups || mixed_qkv.w <= 0)) ||
            (mixed_qkv.dims == 3 && mixed_qkv.c != 1)) {
            return -100;
        }

        const int prefix_len = kernel_size - 1;
        const int total_len = prefix_len + seq_len;

        bool valid_state = conv_state.empty();
        if (!valid_state) {
            if (conv_state.dims == 2 || (conv_state.dims == 3 && conv_state.c == 1)) {
                if ((conv_state.w == kernel_size || conv_state.w == prefix_len) && conv_state.h == groups) {
                    valid_state = true;
                } else if (conv_state.w == groups &&
                           (conv_state.h == kernel_size || conv_state.h == prefix_len)) {
                    valid_state = true;
                }
            }
        }
        if (!valid_state) {
            return -100;
        }

        ncnn::Mat stated_mixed_qkv;
        stated_mixed_qkv.create(groups, total_len, 4u, opt.workspace_allocator);
        if (stated_mixed_qkv.empty()) {
            return -100;
        }

        if (conv_state.empty()) {
            std::memset(stated_mixed_qkv.data, 0, static_cast<size_t>(prefix_len) * groups * sizeof(float));
        } else if (conv_state.h == groups) {
            const int offset = conv_state.w - prefix_len;
            for (int t = 0; t < prefix_len; ++t) {
                float* row = stated_mixed_qkv.row(t);
                for (int g = 0; g < groups; ++g) {
                    row[g] = conv_state.row(g)[offset + t];
                }
            }
        } else {
            const int offset = conv_state.h - prefix_len;
            for (int t = 0; t < prefix_len; ++t) {
                std::memcpy(
                    stated_mixed_qkv.row(t),
                    conv_state.row(offset + t),
                    static_cast<size_t>(groups) * sizeof(float)
                );
            }
        }

        if (mixed_qkv.dims == 1) {
            std::memcpy(
                stated_mixed_qkv.row(prefix_len),
                mixed_qkv.data,
                static_cast<size_t>(groups) * sizeof(float)
            );
        } else if (channel_major) {
            const auto* mixed_data = static_cast<const float*>(mixed_qkv.data);
            for (int g = 0; g < groups; ++g) {
                for (int t = 0; t < seq_len; ++t) {
                    stated_mixed_qkv.row(prefix_len + t)[g] = mixed_data[g * seq_len + t];
                }
            }
        } else {
            std::memcpy(
                stated_mixed_qkv.row(prefix_len),
                mixed_qkv.data,
                static_cast<size_t>(seq_len) * static_cast<size_t>(groups) * sizeof(float)
            );
        }

        if (top_blobs.size() > 1) {
            ncnn::Mat& last_conv_state = top_blobs[1];
            last_conv_state.create(kernel_size, groups, 4u, opt.blob_allocator);
            if (last_conv_state.empty()) {
                return -100;
            }
            for (int g = 0; g < groups; ++g) {
                float* state_row = last_conv_state.row(g);
                for (int k = 0; k < kernel_size; ++k) {
                    state_row[k] = stated_mixed_qkv.row(total_len - kernel_size + k)[g];
                }
            }
        }

        ncnn::Mat& top_blob = top_blobs[0];
        top_blob.create(
            channel_major ? seq_len : groups,
            channel_major ? groups : seq_len,
            4u,
            opt.blob_allocator
        );
        if (top_blob.empty()) {
            return -100;
        }

        const int threads = std::max(1, opt.num_threads);
        auto run_group_range = [&](int g_start, int g_end) {
            for (int g = g_start; g < g_end; ++g) {
                const float* weight = weight_mat.channel(g);
                for (int t = 0; t < seq_len; ++t) {
                    const int base = prefix_len + t;
                    float sum = 0.0f;
                    for (int k = 0; k < kernel_size; ++k) {
                        sum += stated_mixed_qkv.row(base - (kernel_size - 1) + k)[g] * weight[k];
                    }
                    const float silu = sum * (1.0f / (1.0f + std::exp(-sum)));
                    if (channel_major) {
                        top_blob.row(g)[t] = silu;
                    } else {
                        top_blob.row(t)[g] = silu;
                    }
                }
            }
        };

#if defined(__APPLE__)
        if (threads > 1 && groups >= 256) {
            const int chunk = (groups + threads - 1) / threads;
            dispatch_apply(
                static_cast<size_t>(threads),
                dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0),
                ^(size_t tid) {
                    const int s = static_cast<int>(tid) * chunk;
                    const int e = std::min(groups, s + chunk);
                    if (s < e) {
                        run_group_range(s, e);
                    }
                }
            );
        } else {
            run_group_range(0, groups);
        }
#elif defined(_OPENMP)
        #pragma omp parallel for num_threads(threads)
        for (int g = 0; g < groups; ++g) {
            run_group_range(g, g + 1);
        }
#else
        run_group_range(0, groups);
#endif

        return 0;
    }
};

class GatedDeltaRuleLayer final : public ncnn::Layer {
public:
    GatedDeltaRuleLayer() {
        one_blob_only = false;
        support_inplace = false;
    }

    int forward(
        const std::vector<ncnn::Mat>& bottom_blobs,
        std::vector<ncnn::Mat>& top_blobs,
        const ncnn::Option& opt
    ) const override {
        if (bottom_blobs.size() < 7 || top_blobs.empty()) {
            return -100;
        }

        const ncnn::Mat& A_log = bottom_blobs[0];
        const ncnn::Mat& dt_bias = bottom_blobs[1];
        const ncnn::Mat& b = bottom_blobs[2];
        const ncnn::Mat& a = bottom_blobs[3];
        const ncnn::Mat& query = bottom_blobs[4];
        const ncnn::Mat& key = bottom_blobs[5];
        const ncnn::Mat& value = bottom_blobs[6];
        const ncnn::Mat& initial_state = bottom_blobs.size() > 7 ? bottom_blobs[7] : ncnn::Mat();

        const int query_heads = query.h;
        const int num_heads = value.h;
        const int seq_len = query.c;
        const int k_head_dim = query.w;
        const int v_head_dim = value.w;

        if (query_heads <= 0 || num_heads <= 0 || num_heads % query_heads != 0 ||
            seq_len <= 0 || k_head_dim <= 0 || v_head_dim <= 0 ||
            query.dims != 3 || key.dims != 3 || value.dims != 3 ||
            b.dims != 2 || a.dims != 2 || A_log.dims != 1 || dt_bias.dims != 1 ||
            key.w != k_head_dim || key.h != query_heads || key.c != seq_len ||
            value.c != seq_len || b.w != num_heads || b.h != seq_len ||
            a.w != num_heads || a.h != seq_len || A_log.w < num_heads ||
            dt_bias.w < num_heads) {
            return -100;
        }

        if (!initial_state.empty() &&
            (initial_state.dims != 3 || initial_state.w != v_head_dim ||
             initial_state.h != k_head_dim || initial_state.c != num_heads)) {
            return -100;
        }

        ncnn::Mat& top_blob = top_blobs[0];
        top_blob.create(v_head_dim, num_heads, seq_len, 4u, opt.blob_allocator);
        if (top_blob.empty()) {
            return -100;
        }

        ncnn::Mat state_out_workspace;
        ncnn::Mat& state_out = (top_blobs.size() > 1) ? top_blobs[1] : state_out_workspace;
        if (top_blobs.size() > 1) {
            state_out.create(v_head_dim, k_head_dim, num_heads, 4u, opt.blob_allocator);
        } else {
            state_out.create(v_head_dim, k_head_dim, num_heads, 4u, opt.workspace_allocator);
        }
        if (state_out.empty()) {
            return -100;
        }

        const auto* query_data = static_cast<const float*>(query.data);
        const auto* key_data = static_cast<const float*>(key.data);
        const auto* value_data = static_cast<const float*>(value.data);

        ncnn::Mat query_t(k_head_dim, seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat key_t(k_head_dim, seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat value_t(v_head_dim, seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat query_norm(k_head_dim, seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat key_norm(k_head_dim, seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat beta(seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat g(seq_len, num_heads, 4u, opt.workspace_allocator);
        ncnn::Mat core_attn_out(v_head_dim, seq_len, num_heads, 4u, opt.workspace_allocator);

        if (query_t.empty() || key_t.empty() || value_t.empty() ||
            query_norm.empty() || key_norm.empty() ||
            beta.empty() || g.empty() || core_attn_out.empty()) {
            return -100;
        }

        auto* query_t_data = static_cast<float*>(query_t.data);
        auto* key_t_data = static_cast<float*>(key_t.data);
        auto* value_t_data = static_cast<float*>(value_t.data);

        const int repeat = num_heads / query_heads;
        for (int t = 0; t < seq_len; ++t) {
            for (int h = 0; h < num_heads; ++h) {
                const int source_head = (query_heads == num_heads) ? h : (h / repeat);
                std::memcpy(
                    query_t_data + static_cast<size_t>(h * seq_len + t) * static_cast<size_t>(k_head_dim),
                    query_data + static_cast<size_t>(t * query_heads + source_head) * static_cast<size_t>(k_head_dim),
                    static_cast<size_t>(k_head_dim) * sizeof(float)
                );
                std::memcpy(
                    key_t_data + static_cast<size_t>(h * seq_len + t) * static_cast<size_t>(k_head_dim),
                    key_data + static_cast<size_t>(t * query_heads + source_head) * static_cast<size_t>(k_head_dim),
                    static_cast<size_t>(k_head_dim) * sizeof(float)
                );
                std::memcpy(
                    value_t_data + static_cast<size_t>(h * seq_len + t) * static_cast<size_t>(v_head_dim),
                    value_data + static_cast<size_t>(t * num_heads + h) * static_cast<size_t>(v_head_dim),
                    static_cast<size_t>(v_head_dim) * sizeof(float)
                );
            }
        }

        auto* q_norm_data = static_cast<float*>(query_norm.data);
        auto* k_norm_data = static_cast<float*>(key_norm.data);
        l2norm_rows(query_t_data, q_norm_data, num_heads * seq_len, k_head_dim, 1.0e-6f);
        l2norm_rows(key_t_data, k_norm_data, num_heads * seq_len, k_head_dim, 1.0e-6f);

        const auto* b_data = static_cast<const float*>(b.data);
        const auto* a_data = static_cast<const float*>(a.data);
        const auto* A_log_data = static_cast<const float*>(A_log.data);
        const auto* dt_bias_data = static_cast<const float*>(dt_bias.data);

        auto* beta_data = static_cast<float*>(beta.data);
        auto* g_data = static_cast<float*>(g.data);

        for (int h = 0; h < num_heads; ++h) {
            const float exp_A = std::exp(A_log_data[h]);
            const float bias_val = dt_bias_data[h];
            for (int t = 0; t < seq_len; ++t) {
                beta_data[h * seq_len + t] = sigmoidf_fast(b_data[t * num_heads + h]);
                g_data[h * seq_len + t] = -exp_A * softplusf_fast(a_data[t * num_heads + h] + bias_val);
            }
        }

        auto* state_data = static_cast<float*>(state_out.data);
        const size_t total_state_bytes =
            static_cast<size_t>(num_heads) * static_cast<size_t>(k_head_dim) *
            static_cast<size_t>(v_head_dim) * sizeof(float);
        if (!initial_state.empty()) {
            std::memcpy(state_data, initial_state.data, total_state_bytes);
        } else {
            std::memset(state_data, 0, total_state_bytes);
        }

        auto* core_out_data = static_cast<float*>(core_attn_out.data);
        const float scale = 1.0f / std::sqrt(static_cast<float>(k_head_dim));
        const int threads = std::min(std::max(1, opt.num_threads), num_heads);

        auto run_head = [&](int h) {
            gdr_head_sequence(
                q_norm_data + static_cast<size_t>(h * seq_len) * static_cast<size_t>(k_head_dim),
                k_norm_data + static_cast<size_t>(h * seq_len) * static_cast<size_t>(k_head_dim),
                value_t_data + static_cast<size_t>(h * seq_len) * static_cast<size_t>(v_head_dim),
                g_data + static_cast<size_t>(h * seq_len),
                beta_data + static_cast<size_t>(h * seq_len),
                core_out_data + static_cast<size_t>(h * seq_len) * static_cast<size_t>(v_head_dim),
                state_data + static_cast<size_t>(h) * static_cast<size_t>(k_head_dim) * static_cast<size_t>(v_head_dim),
                seq_len,
                k_head_dim,
                v_head_dim,
                scale
            );
        };

#if defined(__APPLE__)
        if (threads > 1) {
            const int chunk = (num_heads + threads - 1) / threads;
            dispatch_apply(
                static_cast<size_t>(threads),
                dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0),
                ^(size_t tid) {
                    const int s = static_cast<int>(tid) * chunk;
                    const int e = std::min(num_heads, s + chunk);
                    for (int h = s; h < e; ++h) {
                        run_head(h);
                    }
                }
            );
        } else {
            for (int h = 0; h < num_heads; ++h) {
                run_head(h);
            }
        }
#elif defined(_OPENMP)
        #pragma omp parallel for num_threads(threads)
        for (int h = 0; h < num_heads; ++h) {
            run_head(h);
        }
#else
        for (int h = 0; h < num_heads; ++h) {
            run_head(h);
        }
#endif

        auto* top_data = static_cast<float*>(top_blob.data);
        for (int h = 0; h < num_heads; ++h) {
            for (int t = 0; t < seq_len; ++t) {
                std::memcpy(
                    top_data + static_cast<size_t>(t * num_heads + h) * static_cast<size_t>(v_head_dim),
                    core_out_data + static_cast<size_t>(h * seq_len + t) * static_cast<size_t>(v_head_dim),
                    static_cast<size_t>(v_head_dim) * sizeof(float)
                );
            }
        }

        return 0;
    }
};

// pnnx quantizes all-zero FP32 weight blocks to int8=-127 with scale=+Inf; GCC x86_64
// -Ofast -ffast-math lowers _mm_div_ps(1.0f, +Inf) in Gemm_x86::pack_B_tile_wq_int8 to
// vrcpps + Newton-Raphson (0 * Inf = NaN) even under -mrecip=none.
class SanitizingInt8WqModelBin final : public ncnn::ModelBin {
public:
    SanitizingInt8WqModelBin(
        const ncnn::ModelBin& inner,
        int constant_n,
        int constant_k,
        int block_size
    ) noexcept
        : inner_(inner),
          constant_n_(constant_n),
          constant_k_(constant_k),
          block_size_(block_size),
          block_count_((constant_k + block_size - 1) / block_size) {}

    ncnn::Mat load(int w, int type) const override {
        ncnn::Mat m = inner_.load(w, type);
        if (m.empty()) {
            return m;
        }
        if (type == 8 && w == constant_k_ * constant_n_) {
            b_data_ = m;
        } else if (type == 1 && !scales_checked_ && w == block_count_ * constant_n_) {
            scales_checked_ = true;
            bool cloned_for_write = false;
            auto* scales = static_cast<float*>(m.data);
            for (int r = 0; r < constant_n_; ++r) {
                const float* check_row = scales + static_cast<size_t>(r) * static_cast<size_t>(block_count_);
                for (int g = 0; g < block_count_; ++g) {
                    if (!std::isfinite(check_row[g]) || check_row[g] == 0.0f) {
                        if (!cloned_for_write) {
                            if (m.refcount == nullptr) {
                                m = m.clone();
                            }
                            if (!b_data_.empty() && b_data_.refcount == nullptr) {
                                b_data_ = b_data_.clone();
                            }
                            scales = static_cast<float*>(m.data);
                            cloned_for_write = true;
                        }
                        float* row_scales = scales + static_cast<size_t>(r) * static_cast<size_t>(block_count_);
                        row_scales[g] = 1.0f;
                        auto* weights = b_data_.empty() ? nullptr : static_cast<signed char*>(b_data_.data);
                        if (weights != nullptr) {
                            const int k0 = g * block_size_;
                            const int max_kk = std::min(block_size_, constant_k_ - k0);
                            if (max_kk > 0) {
                                std::memset(
                                    weights + static_cast<size_t>(r) * static_cast<size_t>(constant_k_) +
                                        static_cast<size_t>(k0),
                                    0,
                                    static_cast<size_t>(max_kk)
                                );
                            }
                        }
                    }
                }
            }
        }
        return m;
    }

private:
    const ncnn::ModelBin& inner_;
    int constant_n_ = 0;
    int constant_k_ = 0;
    int block_size_ = 64;
    int block_count_ = 0;
    mutable ncnn::Mat b_data_;
    mutable bool scales_checked_ = false;
};

class SafeWqGemmLayer final : public ncnn::Layer {
public:
    SafeWqGemmLayer() : inner_(ncnn::create_layer_cpu("Gemm")) {
        sync_from_inner();
    }

    int load_param(const ncnn::ParamDict& pd) override {
        if (!inner_) {
            return -100;
        }
        trans_b_ = pd.get(3, 0);
        constant_b_ = pd.get(5, 0);
        constant_n_ = pd.get(8, 0);
        constant_k_ = pd.get(9, 0);
        quantize_term_ = pd.get(18, 0);
        sync_to_inner();
        const int ret = inner_->load_param(pd);
        sync_from_inner();
        return ret;
    }

    int load_model(const ncnn::ModelBin& mb) override {
        if (!inner_) {
            return -100;
        }
        const int weight_bits = quantize_term_ / 100;
        const int format_code = (quantize_term_ % 100) / 10;
        const int block_code = quantize_term_ % 10;
        const bool is_int8_wq =
            (weight_bits == 8) && (format_code == 0 || format_code == 1) &&
            (block_code >= 0 && block_code <= 2) && (constant_b_ == 1) && (trans_b_ == 1) &&
            (constant_n_ > 0) && (constant_k_ > 0);
        int ret = 0;
        if (is_int8_wq) {
            const int block_size = (block_code == 0) ? 32 : ((block_code == 1) ? 64 : 128);
            SanitizingInt8WqModelBin safe_mb(mb, constant_n_, constant_k_, block_size);
            ret = inner_->load_model(safe_mb);
        } else {
            ret = inner_->load_model(mb);
        }
        sync_from_inner();
        return ret;
    }

    int create_pipeline(const ncnn::Option& opt) override {
        if (!inner_) {
            return -100;
        }
        sync_to_inner();
        const int ret = inner_->create_pipeline(opt);
        sync_from_inner();
        return ret;
    }

    int destroy_pipeline(const ncnn::Option& opt) override {
        return inner_ ? inner_->destroy_pipeline(opt) : 0;
    }

    int forward(
        const std::vector<ncnn::Mat>& bottom_blobs,
        std::vector<ncnn::Mat>& top_blobs,
        const ncnn::Option& opt
    ) const override {
        return inner_ ? inner_->forward(bottom_blobs, top_blobs, opt) : -100;
    }

    int forward(
        const ncnn::Mat& bottom_blob,
        ncnn::Mat& top_blob,
        const ncnn::Option& opt
    ) const override {
        return inner_ ? inner_->forward(bottom_blob, top_blob, opt) : -100;
    }

private:
    void sync_to_inner() noexcept {
        if (!inner_) {
            return;
        }
        inner_->featmask = featmask;
        inner_->bottom_shapes = bottom_shapes;
        inner_->top_shapes = top_shapes;
    }

    void sync_from_inner() noexcept {
        if (!inner_) {
            return;
        }
        one_blob_only = inner_->one_blob_only;
        support_inplace = inner_->support_inplace;
        support_vulkan = false;
        support_packing = inner_->support_packing;
        support_bf16_storage = inner_->support_bf16_storage;
        support_fp16_storage = inner_->support_fp16_storage;
        support_int8_storage = inner_->support_int8_storage;
        support_tensor_storage = false;
        support_vulkan_packing = false;
        support_any_packing = inner_->support_any_packing;
        support_vulkan_any_packing = false;
        support_batch = inner_->support_batch;
        featmask = inner_->featmask;
    }

    std::unique_ptr<ncnn::Layer> inner_;
    int trans_b_ = 0;
    int constant_b_ = 0;
    int constant_n_ = 0;
    int constant_k_ = 0;
    int quantize_term_ = 0;
};

ncnn::Layer* create_safe_wq_gemm(void*) {
    return new SafeWqGemmLayer();
}

void destroy_safe_wq_gemm(ncnn::Layer* layer, void*) {
    delete layer;
}

ncnn::Layer* create_gated_delta_rule(void*) {
    return new GatedDeltaRuleLayer();
}

void destroy_gated_delta_rule(ncnn::Layer* layer, void*) {
    delete layer;
}

ncnn::Layer* create_short_conv(void*) {
    return new ShortConvLayer();
}

void destroy_short_conv(ncnn::Layer* layer, void*) {
    delete layer;
}

}

namespace voxflow_qwen {

void register_safe_wq_gemm_layer(ncnn::Net& net) {
    net.register_custom_layer("Gemm", create_safe_wq_gemm, destroy_safe_wq_gemm);
}

void register_qwen35_custom_layers(ncnn::Net& net) {
    register_safe_wq_gemm_layer(net);
    net.register_custom_layer("GatedDeltaRule", create_gated_delta_rule, destroy_gated_delta_rule);
    net.register_custom_layer("ShortConv", create_short_conv, destroy_short_conv);
}

}
