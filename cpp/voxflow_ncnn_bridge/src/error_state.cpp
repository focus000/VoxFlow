#include "bridge_internal.h"

#include <algorithm>
#include <mutex>
#include <string>

#include "cpu.h"
#include "gpu.h"

namespace voxflow_bridge {

namespace {

thread_local std::string g_tls_error;

std::mutex g_vk_mutex;
bool g_vk_attempted = false;
bool g_vk_ready = false;

}

void set_last_error(const std::string& msg) noexcept {
    try {
        g_tls_error = msg;
    } catch (...) {
    }
}

void set_last_error(const char* msg) noexcept {
    try {
        g_tls_error = (msg != nullptr) ? msg : "unknown ncnn bridge error";
    } catch (...) {
    }
}

bool ensure_vulkan_instance() noexcept {
#if NCNN_VULKAN
    std::lock_guard<std::mutex> lock(g_vk_mutex);
    if (!g_vk_attempted) {
        g_vk_attempted = true;
        // NCNN_SIMPLEVK dynamically loads libvulkan.so.1 / vulkan-1.dll and returns non-zero
        // without aborting when no Vulkan loader or ICD exists on the host machine.
        int rc = ncnn::create_gpu_instance();
        g_vk_ready = (rc == 0);
    }
    return g_vk_ready;
#else
    return false;
#endif
}

int32_t safe_gpu_count() noexcept {
#if NCNN_VULKAN
    if (!ensure_vulkan_instance()) {
        return 0;
    }
    return std::max<int32_t>(0, ncnn::get_gpu_count());
#else
    return 0;
#endif
}

void apply_exec_options(
    ncnn::Option& opt,
    const vf_ncnn_exec_options_t& cfg,
    bool force_fp32_arithmetic_guardrail
) noexcept {
    opt.lightmode = true;
    int32_t default_threads = std::max<int32_t>(1, ncnn::get_physical_big_cpu_count());
    opt.num_threads = (cfg.num_threads > 0) ? cfg.num_threads : std::min<int32_t>(default_threads, 4);
    opt.use_packing_layout = true;
    opt.use_int8_inference = (cfg.use_int8_inference != 0);
    opt.use_mapped_model_loading = (cfg.use_mapped_model_loading != 0);
    opt.use_fp16_packed = (cfg.use_fp16_packed != 0);
    opt.use_fp16_storage = (cfg.use_fp16_storage != 0);
    // Deep unscaled LayerNorm and Mel/LFR reductions in SenseVoice/Zipformer can overflow IEEE-754
    // FP16 max (65504); keep FP32 accumulation when force_fp32_arithmetic_guardrail is set.
    opt.use_fp16_arithmetic = force_fp32_arithmetic_guardrail ? false : (cfg.use_fp16_arithmetic != 0);
    opt.use_cooperative_matrix = (cfg.use_cooperative_matrix != 0);

#if NCNN_VULKAN
    int32_t gpu_count = (cfg.use_vulkan_compute != 0) ? safe_gpu_count() : 0;
    if (cfg.use_vulkan_compute != 0 && gpu_count > 0 && cfg.vulkan_device_index >= 0 &&
        cfg.vulkan_device_index < gpu_count) {
        opt.use_vulkan_compute = true;
        opt.vulkan_device_index = cfg.vulkan_device_index;
        // Tencent/ncnn 20261020 gemm_int8.comp redeclares `gx4`/`gy4` in the
        // `!NCNN_shader_local_memory` branch, failing glslang SPIR-V compilation.
        opt.use_shader_local_memory = true;
    } else {
        opt.use_vulkan_compute = false;
    }
#else
    opt.use_vulkan_compute = false;
#endif
}

}

extern "C" {

const char* vf_ncnn_last_error(void) {
    return voxflow_bridge::g_tls_error.c_str();
}

void vf_ncnn_clear_error(void) {
    voxflow_bridge::g_tls_error.clear();
}

}
