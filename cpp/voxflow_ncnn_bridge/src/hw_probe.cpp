#include "bridge_internal.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <exception>
#include <fstream>
#include <sstream>
#include <string>

#include "cpu.h"
#include "gpu.h"

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#elif defined(__APPLE__)
#include <sys/sysctl.h>
#include <sys/types.h>
#endif

#if defined(__x86_64__) || defined(_M_X64) || defined(__i386__) || defined(_M_IX86)
#if defined(_MSC_VER)
#include <intrin.h>
#else
#include <cpuid.h>
#endif
#endif

namespace {

void copy_cstr_bounded(char* dst, size_t cap, const std::string& src) noexcept {
    if (cap == 0) {
        return;
    }
    size_t n = std::min(cap - 1, src.size());
    if (n > 0) {
        std::memcpy(dst, src.data(), n);
    }
    dst[n] = '\0';
}

std::string trim_ascii(const std::string& s) {
    size_t first = 0;
    while (first < s.size() && (s[first] == ' ' || s[first] == '\t' || s[first] == '\r' || s[first] == '\n')) {
        ++first;
    }
    size_t last = s.size();
    while (last > first && (s[last - 1] == ' ' || s[last - 1] == '\t' || s[last - 1] == '\r' || s[last - 1] == '\n')) {
        --last;
    }
    return s.substr(first, last - first);
}

#if defined(__x86_64__) || defined(_M_X64) || defined(__i386__) || defined(_M_IX86)
void x86_cpuid(uint32_t leaf, uint32_t subleaf, uint32_t out[4]) noexcept {
#if defined(_MSC_VER)
    int regs[4] = {0, 0, 0, 0};
    __cpuidex(regs, static_cast<int>(leaf), static_cast<int>(subleaf));
    for (int i = 0; i < 4; ++i) {
        out[i] = static_cast<uint32_t>(regs[i]);
    }
#else
    __cpuid_count(leaf, subleaf, out[0], out[1], out[2], out[3]);
#endif
}

bool probe_x86_sse42() noexcept {
    uint32_t regs[4] = {0, 0, 0, 0};
    x86_cpuid(0, 0, regs);
    if (regs[0] < 1) {
        return false;
    }
    x86_cpuid(1, 0, regs);
    return ((regs[2] >> 20) & 1u) != 0;
}

std::string probe_x86_brand() {
    uint32_t regs[4] = {0, 0, 0, 0};
    x86_cpuid(0x80000000u, 0, regs);
    if (regs[0] < 0x80000004u) {
        return {};
    }
    char buf[49];
    std::memset(buf, 0, sizeof(buf));
    for (uint32_t i = 0; i < 3; ++i) {
        x86_cpuid(0x80000002u + i, 0, regs);
        std::memcpy(buf + i * 16, regs, 16);
    }
    buf[48] = '\0';
    return trim_ascii(std::string(buf));
}
#endif

std::string probe_cpu_brand() {
#if defined(__x86_64__) || defined(_M_X64) || defined(__i386__) || defined(_M_IX86)
    std::string brand = probe_x86_brand();
    if (!brand.empty()) {
        return brand;
    }
#endif
#if defined(__APPLE__)
    char brand_buf[128];
    size_t brand_len = sizeof(brand_buf) - 1;
    std::memset(brand_buf, 0, sizeof(brand_buf));
    if (sysctlbyname("machdep.cpu.brand_string", brand_buf, &brand_len, nullptr, 0) == 0 && brand_len > 0) {
        std::string val = trim_ascii(std::string(brand_buf));
        if (!val.empty()) {
            return val;
        }
    }
    brand_len = sizeof(brand_buf) - 1;
    std::memset(brand_buf, 0, sizeof(brand_buf));
    if (sysctlbyname("hw.model", brand_buf, &brand_len, nullptr, 0) == 0 && brand_len > 0) {
        std::string val = trim_ascii(std::string(brand_buf));
        if (!val.empty()) {
            return val;
        }
    }
#elif defined(__linux__)
    std::ifstream cpuinfo("/proc/cpuinfo");
    std::string line;
    while (std::getline(cpuinfo, line)) {
        if (line.rfind("model name", 0) == 0 || line.rfind("Processor", 0) == 0) {
            auto colon = line.find(':');
            if (colon != std::string::npos) {
                std::string val = trim_ascii(line.substr(colon + 1));
                if (!val.empty()) {
                    return val;
                }
            }
        }
    }
#endif
    return "Generic CPU";
}

void probe_system_ram_mb(uint64_t& total_mb, uint64_t& avail_mb) noexcept {
    total_mb = 0;
    avail_mb = 0;
#if defined(_WIN32)
    MEMORYSTATUSEX status;
    std::memset(&status, 0, sizeof(status));
    status.dwLength = sizeof(status);
    if (GlobalMemoryStatusEx(&status) != 0) {
        total_mb = static_cast<uint64_t>(status.ullTotalPhys >> 20);
        avail_mb = static_cast<uint64_t>(status.ullAvailPhys >> 20);
    }
#elif defined(__APPLE__)
    uint64_t memsize_bytes = 0;
    size_t memsize_len = sizeof(memsize_bytes);
    if (sysctlbyname("hw.memsize", &memsize_bytes, &memsize_len, nullptr, 0) == 0 && memsize_bytes > 0) {
        total_mb = memsize_bytes >> 20;
        avail_mb = std::max<uint64_t>(total_mb / 2, 4096);
    }
#elif defined(__linux__)
    try {
        std::ifstream meminfo("/proc/meminfo");
        std::string key;
        uint64_t value_kb = 0;
        std::string unit;
        uint64_t mem_total_kb = 0;
        uint64_t mem_avail_kb = 0;
        uint64_t mem_free_kb = 0;
        uint64_t buffers_kb = 0;
        uint64_t cached_kb = 0;
        std::string line;
        while (std::getline(meminfo, line)) {
            std::istringstream iss(line);
            if (!(iss >> key >> value_kb)) {
                continue;
            }
            if (key == "MemTotal:") {
                mem_total_kb = value_kb;
            } else if (key == "MemAvailable:") {
                mem_avail_kb = value_kb;
            } else if (key == "MemFree:") {
                mem_free_kb = value_kb;
            } else if (key == "Buffers:") {
                buffers_kb = value_kb;
            } else if (key == "Cached:") {
                cached_kb = value_kb;
            }
        }
        if (mem_avail_kb == 0) {
            mem_avail_kb = mem_free_kb + buffers_kb + cached_kb;
        }
        total_mb = mem_total_kb >> 10;
        avail_mb = mem_avail_kb >> 10;
    } catch (...) {
    }
#endif
    if (total_mb == 0) {
        total_mb = 8192;
        avail_mb = 4096;
    }
}

}

extern "C" int32_t vf_ncnn_probe_hardware(vf_ncnn_hw_info_t* out_info) {
    if (out_info == nullptr) {
        voxflow_bridge::set_last_error("vf_ncnn_probe_hardware received null out_info");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        std::memset(out_info, 0, sizeof(*out_info));

        copy_cstr_bounded(out_info->cpu_brand, sizeof(out_info->cpu_brand), probe_cpu_brand());

        int logical = ncnn::get_cpu_count();
        int phys = ncnn::get_physical_cpu_count();
        int big = ncnn::get_physical_big_cpu_count();
        out_info->logical_cores = (logical > 0) ? static_cast<uint32_t>(logical) : 1u;
        if (big > 0) {
            out_info->physical_big_cores = static_cast<uint32_t>(big);
        } else if (phys > 0) {
            out_info->physical_big_cores = static_cast<uint32_t>(phys);
        } else {
            out_info->physical_big_cores = out_info->logical_cores;
        }

        probe_system_ram_mb(out_info->total_ram_mb, out_info->available_ram_mb);

        out_info->simd.avx2 = static_cast<uint8_t>(ncnn::cpu_support_x86_avx2() != 0);
        out_info->simd.fma = static_cast<uint8_t>(ncnn::cpu_support_x86_fma() != 0);
        out_info->simd.f16c = static_cast<uint8_t>(ncnn::cpu_support_x86_f16c() != 0);
        out_info->simd.avx_vnni = static_cast<uint8_t>(
            (ncnn::cpu_support_x86_avx_vnni() != 0) || (ncnn::cpu_support_x86_avx_vnni_int8() != 0)
        );
        out_info->simd.avx512f = static_cast<uint8_t>(ncnn::cpu_support_x86_avx512() != 0);
        out_info->simd.avx512_vnni = static_cast<uint8_t>(ncnn::cpu_support_x86_avx512_vnni() != 0);
        out_info->simd.avx512_bf16 = static_cast<uint8_t>(ncnn::cpu_support_x86_avx512_bf16() != 0);
        out_info->simd.avx512_fp16 = static_cast<uint8_t>(ncnn::cpu_support_x86_avx512_fp16() != 0);
#if defined(__x86_64__) || defined(_M_X64) || defined(__i386__) || defined(_M_IX86)
        out_info->simd.sse4_2 = static_cast<uint8_t>(probe_x86_sse42() || out_info->simd.avx2 != 0);
#else
        out_info->simd.sse4_2 = out_info->simd.avx2;
#endif

        out_info->simd.neon = static_cast<uint8_t>(ncnn::cpu_support_arm_neon() != 0);
        out_info->simd.neon_fp16 = static_cast<uint8_t>(ncnn::cpu_support_arm_asimdhp() != 0);
        out_info->simd.neon_dotprod = static_cast<uint8_t>(ncnn::cpu_support_arm_asimddp() != 0);
        out_info->simd.neon_bf16 = static_cast<uint8_t>(ncnn::cpu_support_arm_bf16() != 0);
        out_info->simd.neon_i8mm = static_cast<uint8_t>(ncnn::cpu_support_arm_i8mm() != 0);
        out_info->simd.sve2 = static_cast<uint8_t>(ncnn::cpu_support_arm_sve2() != 0);

#if NCNN_VULKAN
        int32_t gpu_count = voxflow_bridge::safe_gpu_count();
        int32_t capped = std::min<int32_t>(gpu_count, VF_NCNN_MAX_GPUS);
        out_info->gpu_count = static_cast<uint32_t>(capped);
        for (int32_t i = 0; i < capped; ++i) {
            const ncnn::GpuInfo& g = ncnn::get_gpu_info(i);
            vf_ncnn_gpu_info_t& dst = out_info->gpus[i];
            dst.device_index = i;
            const char* raw_name = g.device_name();
            copy_cstr_bounded(
                dst.device_name,
                sizeof(dst.device_name),
                (raw_name != nullptr) ? std::string(raw_name) : std::string("Vulkan Device")
            );
            dst.vendor_id = g.vendor_id();
            dst.device_type = g.type();
            dst.rough_score = g.rough_score();

            uint64_t device_local_bytes = 0;
            const VkPhysicalDeviceMemoryProperties& mem = g.physical_device_memory_properties();
            for (uint32_t h = 0; h < mem.memoryHeapCount; ++h) {
                if ((mem.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) != 0) {
                    device_local_bytes += static_cast<uint64_t>(mem.memoryHeaps[h].size);
                }
            }
            dst.vram_mb = device_local_bytes >> 20;

            dst.fp16_packed = static_cast<uint8_t>(g.support_fp16_packed());
            dst.fp16_storage = static_cast<uint8_t>(g.support_fp16_storage());
            dst.fp16_arithmetic = static_cast<uint8_t>(g.support_fp16_arithmetic());
            dst.int8_packed = static_cast<uint8_t>(g.support_int8_packed());
            dst.int8_storage = static_cast<uint8_t>(g.support_int8_storage());
            dst.int8_arithmetic = static_cast<uint8_t>(g.support_int8_arithmetic());
            dst.bf16_packed = static_cast<uint8_t>(g.support_bf16_packed());
            dst.cooperative_matrix = static_cast<uint8_t>(g.support_cooperative_matrix());
        }
#else
        out_info->gpu_count = 0;
#endif
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_HARDWARE_PROBE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_ncnn_probe_hardware");
        return VF_NCNN_ERR_HARDWARE_PROBE;
    }
}
