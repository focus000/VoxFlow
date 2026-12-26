#include "bridge_internal.h"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <exception>
#include <memory>
#include <string>

#include "mat.h"
#include "net.h"

struct vf_vad_handle {
    ncnn::Net net;
    int32_t in_x = -1;
    int32_t in_h = -1;
    int32_t in_c = -1;
    int32_t out_prob = -1;
    int32_t out_h = -1;
    int32_t out_c = -1;
    ncnn::Mat h;
    ncnn::Mat c;

    void reset_states() {
        h.create(64, 1, 2);
        c.create(64, 1, 2);
        h.fill(0.0f);
        c.fill(0.0f);
    }
};

extern "C" {

int32_t vf_vad_create(const vf_vad_config_t* config, vf_vad_handle_t** out_handle) {
    if (config == nullptr || out_handle == nullptr || config->param_path == nullptr ||
        config->bin_path == nullptr) {
        voxflow_bridge::set_last_error("vf_vad_create received null configuration or path");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    *out_handle = nullptr;

    try {
        auto handle = std::make_unique<vf_vad_handle>();
        voxflow_bridge::apply_exec_options(handle->net.opt, config->opt, true);
        // Silero VAD STFT power scaling (`mul_4 = 1.048576e+06`) exceeds IEEE-754 FP16 max (65504),
        // overflowing `Inf - Inf -> NaN` if intermediate Vulkan blobs use FP16 storage.
        handle->net.opt.use_fp16_packed = false;
        handle->net.opt.use_fp16_storage = false;
        handle->net.opt.use_bf16_storage = false;
        if (config->opt.num_threads <= 0) {
            handle->net.opt.num_threads = 1;
        }

        if (handle->net.load_param(config->param_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load Silero VAD param: ") + config->param_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }
        if (handle->net.load_model(config->bin_path) != 0) {
            voxflow_bridge::set_last_error(
                std::string("failed to load Silero VAD bin: ") + config->bin_path
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        const auto& blobs = handle->net.blobs();
        for (size_t i = 0; i < blobs.size(); ++i) {
            const auto& name = blobs[i].name;
            if (name == "in0") {
                handle->in_x = static_cast<int32_t>(i);
            } else if (name == "in1") {
                handle->in_h = static_cast<int32_t>(i);
            } else if (name == "in2") {
                handle->in_c = static_cast<int32_t>(i);
            } else if (name == "out0") {
                handle->out_prob = static_cast<int32_t>(i);
            } else if (name == "out1") {
                handle->out_h = static_cast<int32_t>(i);
            } else if (name == "out2") {
                handle->out_c = static_cast<int32_t>(i);
            }
        }

        if (handle->in_x < 0 || handle->in_h < 0 || handle->in_c < 0 || handle->out_prob < 0 ||
            handle->out_h < 0 || handle->out_c < 0) {
            voxflow_bridge::set_last_error(
                "Silero VAD network missing expected in0..in2 or out0..out2 blobs"
            );
            return VF_NCNN_ERR_MODEL_LOAD;
        }

        handle->reset_states();
        *out_handle = handle.release();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_MODEL_LOAD;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_vad_create");
        return VF_NCNN_ERR_MODEL_LOAD;
    }
}

void vf_vad_destroy(vf_vad_handle_t* handle) {
    delete handle;
}

int32_t vf_vad_reset(vf_vad_handle_t* handle) {
    if (handle == nullptr) {
        voxflow_bridge::set_last_error("vf_vad_reset received null handle");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    try {
        handle->reset_states();
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_vad_reset");
        return VF_NCNN_ERR_INFERENCE;
    }
}

int32_t vf_vad_process_frame(
    vf_vad_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    float* out_speech_prob
) {
    if (handle == nullptr || pcm_samples == nullptr || out_speech_prob == nullptr) {
        voxflow_bridge::set_last_error("vf_vad_process_frame received null argument");
        return VF_NCNN_ERR_INVALID_VALUE;
    }
    if (sample_count != 512) {
        voxflow_bridge::set_last_error("Silero VAD expects 512 samples (32 ms at 16 kHz)");
        return VF_NCNN_ERR_INVALID_VALUE;
    }

    try {
        ncnn::Mat x(512, 1, 1);
        std::memcpy(static_cast<float*>(x), pcm_samples, 512 * sizeof(float));

        ncnn::Extractor ex = handle->net.create_extractor();
        if (ex.input(handle->in_x, x) != 0 || ex.input(handle->in_h, handle->h) != 0 ||
            ex.input(handle->in_c, handle->c) != 0) {
            voxflow_bridge::set_last_error("Silero VAD extractor input failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        ncnn::Mat out;
        ncnn::Mat next_h;
        ncnn::Mat next_c;
        if (ex.extract(handle->out_prob, out) != 0 || ex.extract(handle->out_h, next_h) != 0 ||
            ex.extract(handle->out_c, next_c) != 0 || out.empty()) {
            voxflow_bridge::set_last_error("Silero VAD extractor output failed");
            return VF_NCNN_ERR_INFERENCE;
        }

        handle->h = next_h;
        handle->c = next_c;

        float p = out[0];
        if (!std::isfinite(p)) {
            p = 0.0f;
        }
        *out_speech_prob = std::clamp(p, 0.0f, 1.0f);
        return VF_NCNN_OK;
    } catch (const std::exception& e) {
        voxflow_bridge::set_last_error(e.what());
        return VF_NCNN_ERR_INFERENCE;
    } catch (...) {
        voxflow_bridge::set_last_error("unexpected exception in vf_vad_process_frame");
        return VF_NCNN_ERR_INFERENCE;
    }
}

}
