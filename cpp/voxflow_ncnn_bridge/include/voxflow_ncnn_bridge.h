#ifndef VOXFLOW_NCNN_BRIDGE_H_
#define VOXFLOW_NCNN_BRIDGE_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VF_NCNN_OK 0
#define VF_NCNN_ERR_INVALID_VALUE (-1)
#define VF_NCNN_ERR_HARDWARE_PROBE (-2)
#define VF_NCNN_ERR_MODEL_LOAD (-3)
#define VF_NCNN_ERR_INFERENCE (-4)

#define VF_NCNN_MAX_GPUS 8

#define VF_LANG_AUTO 0
#define VF_LANG_ZH 3
#define VF_LANG_EN 4
#define VF_LANG_YUE 7
#define VF_LANG_JA 11
#define VF_LANG_KO 12

#define VF_SLM_PROFILE_PROSE_DOCUMENT 0u
#define VF_SLM_PROFILE_CODE_IDE 1u
#define VF_SLM_PROFILE_TERMINAL_CLI 2u
#define VF_SLM_PROFILE_CHAT_MESSAGING 3u
#define VF_SLM_PROFILE_EMAIL 4u
#define VF_SLM_PROFILE_SELECTED_TEXT_COMMAND 5u

/// Returns the thread-local UTF-8 error message from the most recent failed FFI call.
const char* vf_ncnn_last_error(void);

/// Clears the thread-local error buffer on the calling thread.
void vf_ncnn_clear_error(void);

/// Runtime CPU SIMD feature snapshot probed via `ncnn::cpu_support_*` and x86 CPUID.
typedef struct vf_ncnn_simd_info_t {
    uint8_t sse4_2;
    uint8_t avx2;
    uint8_t fma;
    uint8_t f16c;
    uint8_t avx_vnni;
    uint8_t avx512f;
    uint8_t avx512_vnni;
    uint8_t avx512_bf16;
    uint8_t avx512_fp16;
    uint8_t neon;
    uint8_t neon_fp16;
    uint8_t neon_dotprod;
    uint8_t neon_bf16;
    uint8_t neon_i8mm;
    uint8_t sve2;
} vf_ncnn_simd_info_t;

/// Vulkan physical device capability snapshot probed via `ncnn::get_gpu_info()`.
typedef struct vf_ncnn_gpu_info_t {
    int32_t device_index;
    char device_name[128];
    uint32_t vendor_id;
    int32_t device_type;
    uint32_t rough_score;
    uint64_t vram_mb;
    uint8_t fp16_packed;
    uint8_t fp16_storage;
    uint8_t fp16_arithmetic;
    uint8_t int8_packed;
    uint8_t int8_storage;
    uint8_t int8_arithmetic;
    uint8_t bf16_packed;
    uint8_t cooperative_matrix;
} vf_ncnn_gpu_info_t;

/// Full host CPU, memory, SIMD, and Vulkan GPU capability audit.
typedef struct vf_ncnn_hw_info_t {
    char cpu_brand[128];
    uint32_t physical_big_cores;
    uint32_t logical_cores;
    uint64_t total_ram_mb;
    uint64_t available_ram_mb;
    vf_ncnn_simd_info_t simd;
    uint32_t gpu_count;
    vf_ncnn_gpu_info_t gpus[VF_NCNN_MAX_GPUS];
} vf_ncnn_hw_info_t;

/// Probes CPU topology, SIMD ISA flags, system memory, and Vulkan compute devices.
int32_t vf_ncnn_probe_hardware(vf_ncnn_hw_info_t* out_info);

/// Execution policy mapped onto `ncnn::Option`.
typedef struct vf_ncnn_exec_options_t {
    int32_t num_threads;
    uint8_t use_vulkan_compute;
    int32_t vulkan_device_index;
    uint8_t use_fp16_packed;
    uint8_t use_fp16_storage;
    uint8_t use_fp16_arithmetic;
    uint8_t use_int8_inference;
    uint8_t use_cooperative_matrix;
    uint8_t use_mapped_model_loading;
} vf_ncnn_exec_options_t;

typedef struct vf_vad_handle vf_vad_handle_t;

/// Model paths and execution options for Silero VAD (`silero.ncnn.{param,bin}`).
typedef struct vf_vad_config_t {
    const char* param_path;
    const char* bin_path;
    vf_ncnn_exec_options_t opt;
} vf_vad_config_t;

/// Loads Silero VAD weights and initializes recurrent `h` and `c` LSTM state tensors.
int32_t vf_vad_create(const vf_vad_config_t* config, vf_vad_handle_t** out_handle);

/// Releases all resources owned by a `vf_vad_handle_t`.
void vf_vad_destroy(vf_vad_handle_t* handle);

/// Zeros the Silero VAD recurrent LSTM hidden and cell states.
int32_t vf_vad_reset(vf_vad_handle_t* handle);

/// Evaluates one 512-sample (`32 ms` @ 16 kHz) mono PCM frame and writes speech probability `[0.0, 1.0]`.
int32_t vf_vad_process_frame(
    vf_vad_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    float* out_speech_prob
);

/// Borrowed UTF-8 token span aligned with acoustic timestamps in milliseconds.
typedef struct vf_token_span_c_t {
    const char* text_utf8;
    size_t text_len;
    uint64_t start_ms;
    uint64_t end_ms;
    float confidence;
} vf_token_span_c_t;

/// Borrowed UTF-8 transcript view owned by the producing ASR handle until its next mutating call.
typedef struct vf_transcript_view_t {
    const char* text_utf8;
    size_t text_len;
    const char* lang_utf8;
    size_t lang_len;
    const vf_token_span_c_t* tokens;
    size_t token_count;
} vf_transcript_view_t;

typedef struct vf_sensevoice_handle vf_sensevoice_handle_t;

/// Model paths and execution options for `SenseVoiceSmall-INT8` final-pass ASR.
typedef struct vf_sensevoice_config_t {
    const char* param_path;
    const char* bin_path;
    const char* tokens_path;
    vf_ncnn_exec_options_t opt;
} vf_sensevoice_config_t;

/// Loads `SenseVoiceSmall` `.ncnn.{param,bin}` and SentencePiece `tokens.txt`.
int32_t vf_sensevoice_create(
    const vf_sensevoice_config_t* config,
    vf_sensevoice_handle_t** out_handle
);

/// Releases all resources owned by a `vf_sensevoice_handle_t`.
void vf_sensevoice_destroy(vf_sensevoice_handle_t* handle);

/// Runs non-autoregressive 80-dim Kaldi Fbank + 7x6 LFR + SANM-CTC decoding on an utterance buffer.
int32_t vf_sensevoice_decode(
    vf_sensevoice_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    int32_t language_id,
    uint8_t use_itn,
    vf_transcript_view_t* out_view
);

typedef struct vf_zipformer_handle vf_zipformer_handle_t;

/// Model paths and beam-search options for `StreamingZipformer` live ghost-text ASR.
typedef struct vf_zipformer_config_t {
    const char* encoder_param_path;
    const char* encoder_bin_path;
    const char* decoder_param_path;
    const char* decoder_bin_path;
    const char* joiner_param_path;
    const char* joiner_bin_path;
    const char* tokens_path;
    int32_t num_active_paths;
    vf_ncnn_exec_options_t opt;
} vf_zipformer_config_t;

/// Borrowed UTF-8 hotword entry and Aho-Corasick boost score.
typedef struct vf_hotword_entry_c_t {
    const char* phrase_utf8;
    size_t phrase_len;
    float boost_score;
} vf_hotword_entry_c_t;

/// Loads `StreamingZipformer` encoder, decoder, joiner networks and registers custom Zipformer layers.
int32_t vf_zipformer_create(
    const vf_zipformer_config_t* config,
    vf_zipformer_handle_t** out_handle
);

/// Releases all resources owned by a `vf_zipformer_handle_t`.
void vf_zipformer_destroy(vf_zipformer_handle_t* handle);

/// Resets streaming Fbank extractor, 35 Zipformer encoder state tensors, and transducer hypotheses.
int32_t vf_zipformer_reset(vf_zipformer_handle_t* handle);

/// Rebuilds the Aho-Corasick hotword context graph for modified beam search biasing.
int32_t vf_zipformer_set_hotwords(
    vf_zipformer_handle_t* handle,
    const vf_hotword_entry_c_t* entries,
    size_t entry_count
);

/// Pushes mono PCM samples into the streaming Zipformer pipeline and decodes any ready 32-frame chunks.
int32_t vf_zipformer_push_audio(
    vf_zipformer_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint8_t* out_updated,
    vf_transcript_view_t* out_view
);

/// Flushes tail padding frames through the streaming Zipformer pipeline and returns the final stream view.
int32_t vf_zipformer_finish(
    vf_zipformer_handle_t* handle,
    vf_transcript_view_t* out_view
);

/// Runs an isolated full-buffer Zipformer decode with or without hotword context-graph biasing.
int32_t vf_zipformer_decode_full(
    vf_zipformer_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint8_t apply_hotwords,
    vf_transcript_view_t* out_view
);

typedef struct vf_qwen3_asr_handle vf_qwen3_asr_handle_t;

/// Model directory and execution options for multimodal `Qwen3-ASR-0.6B-INT8` and `Qwen3-ASR-1.7B-INT8`.
typedef struct vf_qwen3_asr_config_t {
    const char* model_dir;
    vf_ncnn_exec_options_t opt;
} vf_qwen3_asr_config_t;

/// Loads `Qwen3-ASR` mel, conv, audio encoder, text decoder, memory-mapped shared BF16 embeddings, and BPE tables.
int32_t vf_qwen3_asr_create(
    const vf_qwen3_asr_config_t* config,
    vf_qwen3_asr_handle_t** out_handle
);

/// Releases all resources owned by a `vf_qwen3_asr_handle_t`.
void vf_qwen3_asr_destroy(vf_qwen3_asr_handle_t* handle);

/// Sets optional dictionary hotword context (`UTF-8`) and language hint (`VF_LANG_*`) on `handle`.
int32_t vf_qwen3_asr_set_context_hint(
    vf_qwen3_asr_handle_t* handle,
    const char* context_utf8,
    size_t context_len,
    int32_t language_id
);

/// Runs end-to-end multimodal `Qwen3-ASR` audio encoding and KV-cached greedy decoding on mono PCM samples.
int32_t vf_qwen3_asr_decode(
    vf_qwen3_asr_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint32_t max_new_tokens,
    vf_transcript_view_t* out_view
);

/// Runs `Qwen3-ASR` greedy decoding with an empty system prompt for context-free hotword echo verification.
int32_t vf_qwen3_asr_decode_unbiased(
    vf_qwen3_asr_handle_t* handle,
    const float* pcm_samples,
    size_t sample_count,
    uint32_t sample_rate_hz,
    uint32_t max_new_tokens,
    vf_transcript_view_t* out_view
);

/// Repairs upstream `pnnx` 2-GiB 1-byte signed-int padding and quantizes a BF16 `ncnn` decoder to `18=801` INT8.
int32_t vf_ncnn_quantize_bf16_decoder_to_wq801(
    const char* in_param_path,
    const char* in_bf16_bin_path,
    const char* out_param_path,
    const char* out_wq801_bin_path
);

typedef struct vf_slm_handle vf_slm_handle_t;

/// Model directory and execution options for local `Qwen3-0.6B-INT8`, `Qwen3.5-2B-INT8`, and `Qwen3.5-4B-INT8` `ncnn` SLM polishing.
typedef struct vf_slm_config_t {
    const char* model_dir;
    vf_ncnn_exec_options_t opt;
    uint8_t enable_homophone_correction;
} vf_slm_config_t;

/// Borrowed UTF-8 generation view and micro-stage timing telemetry owned by `vf_slm_handle_t`.
typedef struct vf_slm_view_t {
    const char* text_utf8;
    size_t text_len;
    uint32_t prompt_tokens;
    uint32_t generated_tokens;
    uint64_t prefill_us;
    uint64_t decode_us;
} vf_slm_view_t;

/// Loads `Qwen3` (`0.6B`) or `Qwen3.5` (`2B` / `4B`) INT8 decoder weights, memory-mapped shared embeddings, and Byte-Level BPE tables.
int32_t vf_slm_create(const vf_slm_config_t* config, vf_slm_handle_t** out_handle);

/// Releases all resources owned by a `vf_slm_handle_t`.
void vf_slm_destroy(vf_slm_handle_t* handle);

/// Executes deterministic non-thinking `Qwen3` / `Qwen3.5` polish, homophone correction, or `SelectedTextCommand` transformation using frozen per-profile state snapshots.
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
);

#ifdef __cplusplus
}
#endif

#endif
