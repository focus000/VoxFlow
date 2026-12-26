#ifndef VOXFLOW_NCNN_BRIDGE_INTERNAL_H_
#define VOXFLOW_NCNN_BRIDGE_INTERNAL_H_

#include "voxflow_ncnn_bridge.h"

#include <cstdint>
#include <string>

#include "net.h"
#include "option.h"

namespace voxflow_bridge {

void set_last_error(const std::string& msg) noexcept;
void set_last_error(const char* msg) noexcept;

bool ensure_vulkan_instance() noexcept;
int32_t safe_gpu_count() noexcept;

void apply_exec_options(
    ncnn::Option& opt,
    const vf_ncnn_exec_options_t& cfg,
    bool force_fp32_arithmetic_guardrail
) noexcept;

}

#endif
