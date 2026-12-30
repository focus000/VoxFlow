//! Low-level C99 FFI bindings and safe RAII handles for `cpp/voxflow_ncnn_bridge`
//! (`Tencent/ncnn` + `sherpa-ncnn` + `kaldi-native-fbank`).

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;
use std::ptr::NonNull;
use std::slice;

use voxflow_types::{
    ComputeBackend, Millis, RuntimeProfile, SimdFeatures, TokenSpan, VoxError, VoxResult,
    VulkanDeviceType, VulkanGpuCaps,
};

/// Success status code returned across the C99 `voxflow_ncnn_bridge` boundary (`0` = OK).
pub const VF_NCNN_STATUS_OK: i32 = 0;

/// SenseVoice automatic spoken-language detection prompt ID.
pub const VF_LANG_AUTO: i32 = 0;
/// SenseVoice Mandarin Chinese prompt ID.
pub const VF_LANG_ZH: i32 = 3;
/// SenseVoice English prompt ID.
pub const VF_LANG_EN: i32 = 4;
/// SenseVoice Cantonese prompt ID.
pub const VF_LANG_YUE: i32 = 7;
/// SenseVoice Japanese prompt ID.
pub const VF_LANG_JA: i32 = 11;
/// SenseVoice Korean prompt ID.
pub const VF_LANG_KO: i32 = 12;

/// Prose document SLM cleanup profile tag (`0`).
pub const VF_SLM_PROFILE_PROSE_DOCUMENT: u32 = 0;
/// Code IDE SLM cleanup profile tag (`1`).
pub const VF_SLM_PROFILE_CODE_IDE: u32 = 1;
/// Terminal CLI SLM cleanup profile tag (`2`).
pub const VF_SLM_PROFILE_TERMINAL_CLI: u32 = 2;
/// Chat messaging SLM cleanup profile tag (`3`).
pub const VF_SLM_PROFILE_CHAT_MESSAGING: u32 = 3;
/// Email SLM cleanup profile tag (`4`).
pub const VF_SLM_PROFILE_EMAIL: u32 = 4;
/// Selected-text voice command transformation profile tag (`5`).
pub const VF_SLM_PROFILE_SELECTED_TEXT_COMMAND: u32 = 5;

/// Converts a [`VoxError`] into its negative C99 status code.
pub const fn error_to_status(err: &VoxError) -> i32 {
    err.to_ffi_code()
}

/// Raw C99 types and function declarations matching `voxflow_ncnn_bridge.h`.
pub mod ffi {
    use std::os::raw::c_char;

    pub const VF_NCNN_MAX_GPUS: usize = 8;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct VfNcnnSimdInfo {
        pub sse4_2: u8,
        pub avx2: u8,
        pub fma: u8,
        pub f16c: u8,
        pub avx_vnni: u8,
        pub avx512f: u8,
        pub avx512_vnni: u8,
        pub avx512_bf16: u8,
        pub avx512_fp16: u8,
        pub neon: u8,
        pub neon_fp16: u8,
        pub neon_dotprod: u8,
        pub neon_bf16: u8,
        pub neon_i8mm: u8,
        pub sve2: u8,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct VfNcnnGpuInfo {
        pub device_index: i32,
        pub device_name: [c_char; 128],
        pub vendor_id: u32,
        pub device_type: i32,
        pub rough_score: u32,
        pub vram_mb: u64,
        pub fp16_packed: u8,
        pub fp16_storage: u8,
        pub fp16_arithmetic: u8,
        pub int8_packed: u8,
        pub int8_storage: u8,
        pub int8_arithmetic: u8,
        pub bf16_packed: u8,
        pub cooperative_matrix: u8,
    }

    impl Default for VfNcnnGpuInfo {
        fn default() -> Self {
            Self {
                device_index: 0,
                device_name: [0; 128],
                vendor_id: 0,
                device_type: 4,
                rough_score: 0,
                vram_mb: 0,
                fp16_packed: 0,
                fp16_storage: 0,
                fp16_arithmetic: 0,
                int8_packed: 0,
                int8_storage: 0,
                int8_arithmetic: 0,
                bf16_packed: 0,
                cooperative_matrix: 0,
            }
        }
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct VfNcnnHwInfo {
        pub cpu_brand: [c_char; 128],
        pub physical_big_cores: u32,
        pub logical_cores: u32,
        pub total_ram_mb: u64,
        pub available_ram_mb: u64,
        pub simd: VfNcnnSimdInfo,
        pub gpu_count: u32,
        pub gpus: [VfNcnnGpuInfo; VF_NCNN_MAX_GPUS],
    }

    impl Default for VfNcnnHwInfo {
        fn default() -> Self {
            Self {
                cpu_brand: [0; 128],
                physical_big_cores: 1,
                logical_cores: 1,
                total_ram_mb: 0,
                available_ram_mb: 0,
                simd: VfNcnnSimdInfo::default(),
                gpu_count: 0,
                gpus: [VfNcnnGpuInfo::default(); VF_NCNN_MAX_GPUS],
            }
        }
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct VfNcnnExecOptions {
        pub num_threads: i32,
        pub use_vulkan_compute: u8,
        pub vulkan_device_index: i32,
        pub use_fp16_packed: u8,
        pub use_fp16_storage: u8,
        pub use_fp16_arithmetic: u8,
        pub use_int8_inference: u8,
        pub use_cooperative_matrix: u8,
        pub use_mapped_model_loading: u8,
    }

    #[repr(C)]
    pub struct VfVadHandle {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct VfVadConfig {
        pub param_path: *const c_char,
        pub bin_path: *const c_char,
        pub opt: VfNcnnExecOptions,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct VfTokenSpanC {
        pub text_utf8: *const c_char,
        pub text_len: usize,
        pub start_ms: u64,
        pub end_ms: u64,
        pub confidence: f32,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct VfTranscriptView {
        pub text_utf8: *const c_char,
        pub text_len: usize,
        pub lang_utf8: *const c_char,
        pub lang_len: usize,
        pub tokens: *const VfTokenSpanC,
        pub token_count: usize,
    }

    impl Default for VfTranscriptView {
        fn default() -> Self {
            Self {
                text_utf8: std::ptr::null(),
                text_len: 0,
                lang_utf8: std::ptr::null(),
                lang_len: 0,
                tokens: std::ptr::null(),
                token_count: 0,
            }
        }
    }

    #[repr(C)]
    pub struct VfSenseVoiceHandle {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct VfSenseVoiceConfig {
        pub param_path: *const c_char,
        pub bin_path: *const c_char,
        pub tokens_path: *const c_char,
        pub opt: VfNcnnExecOptions,
    }

    #[repr(C)]
    pub struct VfZipformerHandle {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct VfZipformerConfig {
        pub encoder_param_path: *const c_char,
        pub encoder_bin_path: *const c_char,
        pub decoder_param_path: *const c_char,
        pub decoder_bin_path: *const c_char,
        pub joiner_param_path: *const c_char,
        pub joiner_bin_path: *const c_char,
        pub tokens_path: *const c_char,
        pub num_active_paths: i32,
        pub opt: VfNcnnExecOptions,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct VfHotwordEntryC {
        pub phrase_utf8: *const c_char,
        pub phrase_len: usize,
        pub boost_score: f32,
    }

    #[repr(C)]
    pub struct VfQwen3AsrHandle {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct VfQwen3AsrConfig {
        pub model_dir: *const c_char,
        pub opt: VfNcnnExecOptions,
    }

    #[repr(C)]
    pub struct VfSlmHandle {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct VfSlmConfig {
        pub model_dir: *const c_char,
        pub opt: VfNcnnExecOptions,
        pub enable_homophone_correction: u8,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct VfSlmView {
        pub text_utf8: *const c_char,
        pub text_len: usize,
        pub prompt_tokens: u32,
        pub generated_tokens: u32,
        pub prefill_us: u64,
        pub decode_us: u64,
    }

    impl Default for VfSlmView {
        fn default() -> Self {
            Self {
                text_utf8: std::ptr::null(),
                text_len: 0,
                prompt_tokens: 0,
                generated_tokens: 0,
                prefill_us: 0,
                decode_us: 0,
            }
        }
    }

    #[cfg(not(target_os = "ios"))]
    extern "C" {
        pub fn vf_ncnn_last_error() -> *const c_char;
        pub fn vf_ncnn_clear_error();
        pub fn vf_ncnn_probe_hardware(out_info: *mut VfNcnnHwInfo) -> i32;

        pub fn vf_vad_create(config: *const VfVadConfig, out_handle: *mut *mut VfVadHandle) -> i32;
        pub fn vf_vad_destroy(handle: *mut VfVadHandle);
        pub fn vf_vad_reset(handle: *mut VfVadHandle) -> i32;
        pub fn vf_vad_process_frame(
            handle: *mut VfVadHandle,
            pcm_samples: *const f32,
            sample_count: usize,
            out_speech_prob: *mut f32,
        ) -> i32;

        pub fn vf_sensevoice_create(
            config: *const VfSenseVoiceConfig,
            out_handle: *mut *mut VfSenseVoiceHandle,
        ) -> i32;
        pub fn vf_sensevoice_destroy(handle: *mut VfSenseVoiceHandle);
        pub fn vf_sensevoice_decode(
            handle: *mut VfSenseVoiceHandle,
            pcm_samples: *const f32,
            sample_count: usize,
            sample_rate_hz: u32,
            language_id: i32,
            use_itn: u8,
            out_view: *mut VfTranscriptView,
        ) -> i32;

        pub fn vf_zipformer_create(
            config: *const VfZipformerConfig,
            out_handle: *mut *mut VfZipformerHandle,
        ) -> i32;
        pub fn vf_zipformer_destroy(handle: *mut VfZipformerHandle);
        pub fn vf_zipformer_reset(handle: *mut VfZipformerHandle) -> i32;
        pub fn vf_zipformer_set_hotwords(
            handle: *mut VfZipformerHandle,
            entries: *const VfHotwordEntryC,
            entry_count: usize,
        ) -> i32;
        pub fn vf_zipformer_push_audio(
            handle: *mut VfZipformerHandle,
            pcm_samples: *const f32,
            sample_count: usize,
            sample_rate_hz: u32,
            out_updated: *mut u8,
            out_view: *mut VfTranscriptView,
        ) -> i32;
        pub fn vf_zipformer_finish(
            handle: *mut VfZipformerHandle,
            out_view: *mut VfTranscriptView,
        ) -> i32;
        pub fn vf_zipformer_decode_full(
            handle: *mut VfZipformerHandle,
            pcm_samples: *const f32,
            sample_count: usize,
            sample_rate_hz: u32,
            apply_hotwords: u8,
            out_view: *mut VfTranscriptView,
        ) -> i32;

        pub fn vf_qwen3_asr_create(
            config: *const VfQwen3AsrConfig,
            out_handle: *mut *mut VfQwen3AsrHandle,
        ) -> i32;
        pub fn vf_qwen3_asr_destroy(handle: *mut VfQwen3AsrHandle);
        pub fn vf_qwen3_asr_set_context_hint(
            handle: *mut VfQwen3AsrHandle,
            context_utf8: *const c_char,
            context_len: usize,
            language_id: i32,
        ) -> i32;
        pub fn vf_qwen3_asr_decode(
            handle: *mut VfQwen3AsrHandle,
            pcm_samples: *const f32,
            sample_count: usize,
            sample_rate_hz: u32,
            max_new_tokens: u32,
            out_view: *mut VfTranscriptView,
        ) -> i32;
        pub fn vf_qwen3_asr_decode_unbiased(
            handle: *mut VfQwen3AsrHandle,
            pcm_samples: *const f32,
            sample_count: usize,
            sample_rate_hz: u32,
            max_new_tokens: u32,
            out_view: *mut VfTranscriptView,
        ) -> i32;
        pub fn vf_ncnn_quantize_bf16_decoder_to_wq801(
            in_param_path: *const c_char,
            in_bf16_bin_path: *const c_char,
            out_param_path: *const c_char,
            out_wq801_bin_path: *const c_char,
        ) -> i32;

        pub fn vf_slm_create(
            config: *const VfSlmConfig,
            out_handle: *mut *mut VfSlmHandle,
        ) -> i32;
        pub fn vf_slm_destroy(handle: *mut VfSlmHandle);
        pub fn vf_slm_rewrite(
            handle: *mut VfSlmHandle,
            profile_tag: u32,
            raw_text_utf8: *const c_char,
            raw_text_len: usize,
            selected_text_utf8: *const c_char,
            selected_text_len: usize,
            max_new_tokens: u32,
            budget_ms: u64,
            out_view: *mut VfSlmView,
        ) -> i32;
    }
}

/// Returns the most recent thread-local error message emitted by `voxflow_ncnn_bridge`.
pub fn last_bridge_error() -> String {
    #[cfg(not(target_os = "ios"))]
    unsafe {
        let ptr = ffi::vf_ncnn_last_error();
        if ptr.is_null() {
            return "unknown ncnn bridge error".to_owned();
        }
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
    #[cfg(target_os = "ios")]
    {
        "ncnn bridge disabled on Apple targets (use CoreML ANE vtable)".to_owned()
    }
}

fn c_char_array_to_string(buf: &[c_char]) -> String {
    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..nul_pos].iter().map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

fn path_to_cstring(path: &Path, field: &'static str) -> VoxResult<CString> {
    let s = path.to_str().ok_or_else(|| VoxError::InvalidValue {
        field,
        reason: format!("non-UTF-8 model path: {}", path.display()),
    })?;
    CString::new(s).map_err(|_| VoxError::InvalidValue {
        field,
        reason: "model path contains interior NUL byte".to_owned(),
    })
}

/// Host hardware snapshot returned by [`probe_ncnn_hardware`].
#[derive(Debug, Clone)]
pub struct ProbedNcnnHardware {
    pub cpu_brand: String,
    pub physical_big_cores: u32,
    pub logical_cores: u32,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub simd: SimdFeatures,
    pub vulkan_devices: Vec<VulkanGpuCaps>,
}

/// Probes host CPU topology, SIMD ISA flags, RAM, and Vulkan GPUs via `voxflow_ncnn_bridge`.
pub fn probe_ncnn_hardware() -> VoxResult<ProbedNcnnHardware> {
    #[cfg(not(target_os = "ios"))]
    {
        let mut raw = ffi::VfNcnnHwInfo::default();
        let rc = unsafe { ffi::vf_ncnn_probe_hardware(&mut raw) };
        if rc != VF_NCNN_STATUS_OK {
            return Err(VoxError::HardwareProbe {
                detail: last_bridge_error(),
            });
        }

        let simd = SimdFeatures {
            sse4_2: raw.simd.sse4_2 != 0,
            avx2: raw.simd.avx2 != 0,
            fma: raw.simd.fma != 0,
            f16c: raw.simd.f16c != 0,
            avx_vnni: raw.simd.avx_vnni != 0,
            avx512f: raw.simd.avx512f != 0,
            avx512_vnni: raw.simd.avx512_vnni != 0,
            avx512_bf16: raw.simd.avx512_bf16 != 0,
            avx512_fp16: raw.simd.avx512_fp16 != 0,
            neon: raw.simd.neon != 0,
            neon_fp16: raw.simd.neon_fp16 != 0,
            neon_dotprod: raw.simd.neon_dotprod != 0,
            neon_bf16: raw.simd.neon_bf16 != 0,
            neon_i8mm: raw.simd.neon_i8mm != 0,
            sve2: raw.simd.sve2 != 0,
        };

        let gpu_count = (raw.gpu_count as usize).min(ffi::VF_NCNN_MAX_GPUS);
        let mut vulkan_devices = Vec::with_capacity(gpu_count);
        for g in &raw.gpus[..gpu_count] {
            vulkan_devices.push(VulkanGpuCaps {
                device_index: g.device_index,
                device_name: c_char_array_to_string(&g.device_name),
                vendor_id: g.vendor_id,
                device_type: VulkanDeviceType::from_ncnn_type(g.device_type),
                rough_score: g.rough_score,
                vram_mb: g.vram_mb,
                fp16_packed: g.fp16_packed != 0,
                fp16_storage: g.fp16_storage != 0,
                fp16_arithmetic: g.fp16_arithmetic != 0,
                int8_packed: g.int8_packed != 0,
                int8_storage: g.int8_storage != 0,
                int8_arithmetic: g.int8_arithmetic != 0,
                bf16_packed: g.bf16_packed != 0,
                cooperative_matrix: g.cooperative_matrix != 0,
            });
        }

        Ok(ProbedNcnnHardware {
            cpu_brand: c_char_array_to_string(&raw.cpu_brand),
            physical_big_cores: raw.physical_big_cores.max(1),
            logical_cores: raw.logical_cores.max(1),
            total_ram_mb: raw.total_ram_mb,
            available_ram_mb: raw.available_ram_mb,
            simd,
            vulkan_devices,
        })
    }
    #[cfg(target_os = "ios")]
    {
        Err(VoxError::HardwareProbe {
            detail: last_bridge_error(),
        })
    }
}

/// Safe `ncnn::Option` execution settings derived from [`RuntimeProfile`].
#[derive(Debug, Clone, Copy)]
pub struct ExecOptions {
    pub num_threads: u32,
    pub use_vulkan_compute: bool,
    pub vulkan_device_index: i32,
    pub use_fp16_packed: bool,
    pub use_fp16_storage: bool,
    pub use_fp16_arithmetic: bool,
    pub use_int8_inference: bool,
    pub use_cooperative_matrix: bool,
    pub use_mapped_model_loading: bool,
}

impl Default for ExecOptions {
    fn default() -> Self {
        Self {
            num_threads: 4,
            use_vulkan_compute: false,
            vulkan_device_index: 0,
            use_fp16_packed: false,
            use_fp16_storage: false,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: false,
            use_mapped_model_loading: true,
        }
    }
}

impl ExecOptions {
    /// Builds streaming-path options (Zipformer / VAD) from a [`RuntimeProfile`].
    pub fn for_streaming(profile: &RuntimeProfile) -> Self {
        let (use_vk, dev_idx) = match profile.backend {
            ComputeBackend::NcnnVulkan { device_index } => (true, device_index),
            ComputeBackend::NcnnHybridVulkanCpu { .. }
            | ComputeBackend::NcnnCpuSimd
            | ComputeBackend::CoreMlAne => (false, 0),
        };
        Self {
            num_threads: profile.streaming_threads.max(1),
            use_vulkan_compute: use_vk,
            vulkan_device_index: dev_idx,
            use_fp16_packed: profile.use_fp16_packed && use_vk,
            use_fp16_storage: profile.use_fp16_storage && use_vk,
            use_fp16_arithmetic: false,
            use_int8_inference: profile.use_int8_inference,
            use_cooperative_matrix: profile.use_cooperative_matrix && use_vk,
            use_mapped_model_loading: profile.use_mapped_model_loading,
        }
    }

    /// Builds final-pass batch ASR options (SenseVoiceSmall) from a [`RuntimeProfile`].
    pub fn for_batch_final(profile: &RuntimeProfile) -> Self {
        let (use_vk, dev_idx) = match profile.backend {
            ComputeBackend::NcnnVulkan { device_index }
            | ComputeBackend::NcnnHybridVulkanCpu { device_index } => (true, device_index),
            ComputeBackend::NcnnCpuSimd | ComputeBackend::CoreMlAne => (false, 0),
        };
        Self {
            num_threads: profile.batch_threads.max(1),
            use_vulkan_compute: use_vk,
            vulkan_device_index: dev_idx,
            use_fp16_packed: profile.use_fp16_packed && use_vk,
            use_fp16_storage: profile.use_fp16_storage && use_vk,
            use_fp16_arithmetic: false,
            use_int8_inference: profile.use_int8_inference,
            use_cooperative_matrix: profile.use_cooperative_matrix && use_vk,
            use_mapped_model_loading: profile.use_mapped_model_loading,
        }
    }

    fn to_ffi(self) -> ffi::VfNcnnExecOptions {
        ffi::VfNcnnExecOptions {
            num_threads: self.num_threads as i32,
            use_vulkan_compute: u8::from(self.use_vulkan_compute),
            vulkan_device_index: self.vulkan_device_index,
            use_fp16_packed: u8::from(self.use_fp16_packed),
            use_fp16_storage: u8::from(self.use_fp16_storage),
            use_fp16_arithmetic: u8::from(self.use_fp16_arithmetic),
            use_int8_inference: u8::from(self.use_int8_inference),
            use_cooperative_matrix: u8::from(self.use_cooperative_matrix),
            use_mapped_model_loading: u8::from(self.use_mapped_model_loading),
        }
    }
}

/// Owned transcript copy materialized safely from a borrowed [`ffi::VfTranscriptView`].
#[derive(Debug, Clone, Default)]
pub struct DecodedTranscript {
    pub text: String,
    pub detected_language: Option<String>,
    pub tokens: Vec<TokenSpan>,
}

unsafe fn copy_transcript_view(view: &ffi::VfTranscriptView) -> DecodedTranscript {
    let text = if !view.text_utf8.is_null() && view.text_len > 0 {
        let bytes = slice::from_raw_parts(view.text_utf8 as *const u8, view.text_len);
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        String::new()
    };

    let detected_language = if !view.lang_utf8.is_null() && view.lang_len > 0 {
        let bytes = slice::from_raw_parts(view.lang_utf8 as *const u8, view.lang_len);
        let s = String::from_utf8_lossy(bytes).trim().to_owned();
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    };

    let mut tokens = Vec::with_capacity(view.token_count);
    if !view.tokens.is_null() && view.token_count > 0 {
        let raw_spans = slice::from_raw_parts(view.tokens, view.token_count);
        for sp in raw_spans {
            let tok_text = if !sp.text_utf8.is_null() && sp.text_len > 0 {
                let bytes = slice::from_raw_parts(sp.text_utf8 as *const u8, sp.text_len);
                String::from_utf8_lossy(bytes).into_owned()
            } else {
                String::new()
            };
            tokens.push(TokenSpan {
                text: tok_text,
                start_ms: Millis::new(sp.start_ms),
                end_ms: Millis::new(sp.end_ms),
                confidence: sp.confidence,
            });
        }
    }

    DecodedTranscript {
        text,
        detected_language,
        tokens,
    }
}

/// Safe RAII wrapper around `vf_vad_handle_t` (`Silero VAD` on `ncnn`).
pub struct SafeSileroVad {
    ptr: NonNull<ffi::VfVadHandle>,
}

unsafe impl Send for SafeSileroVad {}

impl SafeSileroVad {
    /// Loads `silero.ncnn.param` and `silero.ncnn.bin` with the specified [`ExecOptions`].
    pub fn load(param_path: &Path, bin_path: &Path, opt: ExecOptions) -> VoxResult<Self> {
        let c_param = path_to_cstring(param_path, "vad_param_path")?;
        let c_bin = path_to_cstring(bin_path, "vad_bin_path")?;

        #[cfg(not(target_os = "ios"))]
        {
            let cfg = ffi::VfVadConfig {
                param_path: c_param.as_ptr(),
                bin_path: c_bin.as_ptr(),
                opt: opt.to_ffi(),
            };
            let mut handle: *mut ffi::VfVadHandle = std::ptr::null_mut();
            let rc = unsafe { ffi::vf_vad_create(&cfg, &mut handle) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::ModelLoad {
                    model_id: "silero-vad".to_owned(),
                    detail: last_bridge_error(),
                });
            }
            let ptr = NonNull::new(handle).ok_or_else(|| VoxError::ModelLoad {
                model_id: "silero-vad".to_owned(),
                detail: "vf_vad_create returned null handle".to_owned(),
            })?;
            Ok(Self { ptr })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (c_param, c_bin, opt);
            Err(VoxError::ModelLoad {
                model_id: "silero-vad".to_owned(),
                detail: last_bridge_error(),
            })
        }
    }

    /// Resets the internal LSTM `h` and `c` state tensors to zero.
    pub fn reset(&mut self) -> VoxResult<()> {
        #[cfg(not(target_os = "ios"))]
        {
            let rc = unsafe { ffi::vf_vad_reset(self.ptr.as_ptr()) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "silero_vad_reset",
                    detail: last_bridge_error(),
                });
            }
            Ok(())
        }
        #[cfg(target_os = "ios")]
        {
            Ok(())
        }
    }

    /// Evaluates one 512-sample (`32 ms` @ 16 kHz) frame and returns speech probability `[0.0, 1.0]`.
    pub fn process_frame(&mut self, pcm_512: &[f32]) -> VoxResult<f32> {
        if pcm_512.len() != 512 {
            return Err(VoxError::InvalidValue {
                field: "pcm_512",
                reason: format!("Silero VAD requires 512 samples, got {}", pcm_512.len()),
            });
        }
        #[cfg(not(target_os = "ios"))]
        {
            let mut prob = 0.0_f32;
            let rc = unsafe {
                ffi::vf_vad_process_frame(
                    self.ptr.as_ptr(),
                    pcm_512.as_ptr(),
                    pcm_512.len(),
                    &mut prob,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "silero_vad_frame",
                    detail: last_bridge_error(),
                });
            }
            Ok(prob)
        }
        #[cfg(target_os = "ios")]
        {
            Err(VoxError::Inference {
                stage: "silero_vad_frame",
                detail: last_bridge_error(),
            })
        }
    }
}

impl Drop for SafeSileroVad {
    fn drop(&mut self) {
        #[cfg(not(target_os = "ios"))]
        unsafe {
            ffi::vf_vad_destroy(self.ptr.as_ptr());
        }
    }
}

/// Safe RAII wrapper around `vf_sensevoice_handle_t` (`SenseVoiceSmall-INT8` on `ncnn`).
pub struct SafeSenseVoice {
    ptr: NonNull<ffi::VfSenseVoiceHandle>,
}

unsafe impl Send for SafeSenseVoice {}

impl SafeSenseVoice {
    /// Loads `model.ncnn.param`, `model.ncnn.bin`, and `tokens.txt` for `SenseVoiceSmall`.
    pub fn load(
        param_path: &Path,
        bin_path: &Path,
        tokens_path: &Path,
        opt: ExecOptions,
    ) -> VoxResult<Self> {
        let c_param = path_to_cstring(param_path, "sensevoice_param_path")?;
        let c_bin = path_to_cstring(bin_path, "sensevoice_bin_path")?;
        let c_tokens = path_to_cstring(tokens_path, "sensevoice_tokens_path")?;

        #[cfg(not(target_os = "ios"))]
        {
            let cfg = ffi::VfSenseVoiceConfig {
                param_path: c_param.as_ptr(),
                bin_path: c_bin.as_ptr(),
                tokens_path: c_tokens.as_ptr(),
                opt: opt.to_ffi(),
            };
            let mut handle: *mut ffi::VfSenseVoiceHandle = std::ptr::null_mut();
            let rc = unsafe { ffi::vf_sensevoice_create(&cfg, &mut handle) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::ModelLoad {
                    model_id: "sense-voice-int8".to_owned(),
                    detail: last_bridge_error(),
                });
            }
            let ptr = NonNull::new(handle).ok_or_else(|| VoxError::ModelLoad {
                model_id: "sense-voice-int8".to_owned(),
                detail: "vf_sensevoice_create returned null handle".to_owned(),
            })?;
            Ok(Self { ptr })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (c_param, c_bin, c_tokens, opt);
            Err(VoxError::ModelLoad {
                model_id: "sense-voice-int8".to_owned(),
                detail: last_bridge_error(),
            })
        }
    }

    /// Decodes a complete mono PCM utterance with 80-dim Fbank + 7x6 LFR + SANM-CTC.
    pub fn decode(
        &mut self,
        pcm: &[f32],
        sample_rate_hz: u32,
        language_id: i32,
        use_itn: bool,
    ) -> VoxResult<DecodedTranscript> {
        #[cfg(not(target_os = "ios"))]
        {
            let mut view = ffi::VfTranscriptView::default();
            let pcm_ptr = if pcm.is_empty() {
                std::ptr::null()
            } else {
                pcm.as_ptr()
            };
            let rc = unsafe {
                ffi::vf_sensevoice_decode(
                    self.ptr.as_ptr(),
                    pcm_ptr,
                    pcm.len(),
                    sample_rate_hz,
                    language_id,
                    u8::from(use_itn),
                    &mut view,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "sensevoice_decode",
                    detail: last_bridge_error(),
                });
            }
            Ok(unsafe { copy_transcript_view(&view) })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (pcm, sample_rate_hz, language_id, use_itn);
            Err(VoxError::Inference {
                stage: "sensevoice_decode",
                detail: last_bridge_error(),
            })
        }
    }
}

impl Drop for SafeSenseVoice {
    fn drop(&mut self) {
        #[cfg(not(target_os = "ios"))]
        unsafe {
            ffi::vf_sensevoice_destroy(self.ptr.as_ptr());
        }
    }
}

/// Safe RAII wrapper around `vf_zipformer_handle_t` (`StreamingZipformer` on `ncnn`).
pub struct SafeZipformer {
    ptr: NonNull<ffi::VfZipformerHandle>,
}

unsafe impl Send for SafeZipformer {}

impl SafeZipformer {
    /// Loads `StreamingZipformer` encoder, decoder, joiner `.ncnn.{param,bin}` and `tokens.txt`.
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        encoder_param: &Path,
        encoder_bin: &Path,
        decoder_param: &Path,
        decoder_bin: &Path,
        joiner_param: &Path,
        joiner_bin: &Path,
        tokens_path: &Path,
        num_active_paths: u32,
        opt: ExecOptions,
    ) -> VoxResult<Self> {
        let c_ep = path_to_cstring(encoder_param, "zipformer_encoder_param")?;
        let c_eb = path_to_cstring(encoder_bin, "zipformer_encoder_bin")?;
        let c_dp = path_to_cstring(decoder_param, "zipformer_decoder_param")?;
        let c_db = path_to_cstring(decoder_bin, "zipformer_decoder_bin")?;
        let c_jp = path_to_cstring(joiner_param, "zipformer_joiner_param")?;
        let c_jb = path_to_cstring(joiner_bin, "zipformer_joiner_bin")?;
        let c_tok = path_to_cstring(tokens_path, "zipformer_tokens")?;

        #[cfg(not(target_os = "ios"))]
        {
            let cfg = ffi::VfZipformerConfig {
                encoder_param_path: c_ep.as_ptr(),
                encoder_bin_path: c_eb.as_ptr(),
                decoder_param_path: c_dp.as_ptr(),
                decoder_bin_path: c_db.as_ptr(),
                joiner_param_path: c_jp.as_ptr(),
                joiner_bin_path: c_jb.as_ptr(),
                tokens_path: c_tok.as_ptr(),
                num_active_paths: num_active_paths.max(1) as i32,
                opt: opt.to_ffi(),
            };
            let mut handle: *mut ffi::VfZipformerHandle = std::ptr::null_mut();
            let rc = unsafe { ffi::vf_zipformer_create(&cfg, &mut handle) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::ModelLoad {
                    model_id: "streaming-zipformer-small".to_owned(),
                    detail: last_bridge_error(),
                });
            }
            let ptr = NonNull::new(handle).ok_or_else(|| VoxError::ModelLoad {
                model_id: "streaming-zipformer-small".to_owned(),
                detail: "vf_zipformer_create returned null handle".to_owned(),
            })?;
            Ok(Self { ptr })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (c_ep, c_eb, c_dp, c_db, c_jp, c_jb, c_tok, num_active_paths, opt);
            Err(VoxError::ModelLoad {
                model_id: "streaming-zipformer-small".to_owned(),
                detail: last_bridge_error(),
            })
        }
    }

    /// Resets streaming feature buffers and recurrent Zipformer encoder/decoder state.
    pub fn reset(&mut self) -> VoxResult<()> {
        #[cfg(not(target_os = "ios"))]
        {
            let rc = unsafe { ffi::vf_zipformer_reset(self.ptr.as_ptr()) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "zipformer_reset",
                    detail: last_bridge_error(),
                });
            }
            Ok(())
        }
        #[cfg(target_os = "ios")]
        {
            Ok(())
        }
    }

    /// Configures Aho-Corasick hotword phrases and boost scores for modified beam search.
    pub fn set_hotwords(&mut self, hotwords: &[(String, f32)]) -> VoxResult<()> {
        #[cfg(not(target_os = "ios"))]
        {
            let raw_entries: Vec<ffi::VfHotwordEntryC> = hotwords
                .iter()
                .map(|(phrase, score)| ffi::VfHotwordEntryC {
                    phrase_utf8: phrase.as_ptr() as *const c_char,
                    phrase_len: phrase.len(),
                    boost_score: *score,
                })
                .collect();
            let entries_ptr = if raw_entries.is_empty() {
                std::ptr::null()
            } else {
                raw_entries.as_ptr()
            };
            let rc = unsafe {
                ffi::vf_zipformer_set_hotwords(self.ptr.as_ptr(), entries_ptr, raw_entries.len())
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "zipformer_set_hotwords",
                    detail: last_bridge_error(),
                });
            }
            Ok(())
        }
        #[cfg(target_os = "ios")]
        {
            let _ = hotwords;
            Ok(())
        }
    }

    /// Pushes mono PCM audio into the streaming pipeline and returns `(decoded_chunk, partial)`.
    pub fn push_audio(
        &mut self,
        pcm: &[f32],
        sample_rate_hz: u32,
    ) -> VoxResult<(bool, DecodedTranscript)> {
        #[cfg(not(target_os = "ios"))]
        {
            let mut updated = 0_u8;
            let mut view = ffi::VfTranscriptView::default();
            let pcm_ptr = if pcm.is_empty() {
                std::ptr::null()
            } else {
                pcm.as_ptr()
            };
            let rc = unsafe {
                ffi::vf_zipformer_push_audio(
                    self.ptr.as_ptr(),
                    pcm_ptr,
                    pcm.len(),
                    sample_rate_hz,
                    &mut updated,
                    &mut view,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "zipformer_push_audio",
                    detail: last_bridge_error(),
                });
            }
            Ok((updated != 0, unsafe { copy_transcript_view(&view) }))
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (pcm, sample_rate_hz);
            Err(VoxError::Inference {
                stage: "zipformer_push_audio",
                detail: last_bridge_error(),
            })
        }
    }

    /// Flushes tail padding through the live Zipformer stream and resets for the next utterance.
    pub fn finish(&mut self) -> VoxResult<DecodedTranscript> {
        #[cfg(not(target_os = "ios"))]
        {
            let mut view = ffi::VfTranscriptView::default();
            let rc = unsafe { ffi::vf_zipformer_finish(self.ptr.as_ptr(), &mut view) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "zipformer_finish",
                    detail: last_bridge_error(),
                });
            }
            Ok(unsafe { copy_transcript_view(&view) })
        }
        #[cfg(target_os = "ios")]
        {
            Err(VoxError::Inference {
                stage: "zipformer_finish",
                detail: last_bridge_error(),
            })
        }
    }

    /// Runs an isolated full-utterance Zipformer decode with or without hotword biasing.
    pub fn decode_full(
        &mut self,
        pcm: &[f32],
        sample_rate_hz: u32,
        apply_hotwords: bool,
    ) -> VoxResult<DecodedTranscript> {
        #[cfg(not(target_os = "ios"))]
        {
            let mut view = ffi::VfTranscriptView::default();
            let pcm_ptr = if pcm.is_empty() {
                std::ptr::null()
            } else {
                pcm.as_ptr()
            };
            let rc = unsafe {
                ffi::vf_zipformer_decode_full(
                    self.ptr.as_ptr(),
                    pcm_ptr,
                    pcm.len(),
                    sample_rate_hz,
                    u8::from(apply_hotwords),
                    &mut view,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "zipformer_decode_full",
                    detail: last_bridge_error(),
                });
            }
            Ok(unsafe { copy_transcript_view(&view) })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (pcm, sample_rate_hz, apply_hotwords);
            Err(VoxError::Inference {
                stage: "zipformer_decode_full",
                detail: last_bridge_error(),
            })
        }
    }
}

impl Drop for SafeZipformer {
    fn drop(&mut self) {
        #[cfg(not(target_os = "ios"))]
        unsafe {
            ffi::vf_zipformer_destroy(self.ptr.as_ptr());
        }
    }
}

/// Safe RAII wrapper around `vf_qwen3_asr_handle_t` (`Qwen3-ASR-0.6B-INT8` and `Qwen3-ASR-1.7B-INT8` on `ncnn`).
pub struct SafeQwen3Asr {
    ptr: NonNull<ffi::VfQwen3AsrHandle>,
}

unsafe impl Send for SafeQwen3Asr {}

impl SafeQwen3Asr {
    /// Loads a multimodal `Qwen3-ASR` bundle directory containing `model.json`, `.ncnn.{param,bin}`, `vocab.txt`, and `merges.txt`.
    pub fn load(model_dir: &Path, opt: ExecOptions) -> VoxResult<Self> {
        let c_dir = path_to_cstring(model_dir, "qwen3_asr_model_dir")?;
        let model_label = model_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("qwen3-asr")
            .to_owned();

        #[cfg(not(target_os = "ios"))]
        {
            let cfg = ffi::VfQwen3AsrConfig {
                model_dir: c_dir.as_ptr(),
                opt: opt.to_ffi(),
            };
            let mut handle: *mut ffi::VfQwen3AsrHandle = std::ptr::null_mut();
            let rc = unsafe { ffi::vf_qwen3_asr_create(&cfg, &mut handle) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::ModelLoad {
                    model_id: model_label,
                    detail: last_bridge_error(),
                });
            }
            let ptr = NonNull::new(handle).ok_or_else(|| VoxError::ModelLoad {
                model_id: model_label,
                detail: "vf_qwen3_asr_create returned null handle".to_owned(),
            })?;
            Ok(Self { ptr })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (c_dir, opt);
            Err(VoxError::ModelLoad {
                model_id: model_label,
                detail: last_bridge_error(),
            })
        }
    }

    /// Configures optional dictionary hotwords (`context`) and language hint (`VF_LANG_*`) on `Qwen3-ASR`.
    pub fn set_context_hint(&mut self, context: &str, language_id: i32) -> VoxResult<()> {
        #[cfg(not(target_os = "ios"))]
        {
            let ctx_ptr = if context.is_empty() {
                std::ptr::null()
            } else {
                context.as_ptr().cast::<c_char>()
            };
            let rc = unsafe {
                ffi::vf_qwen3_asr_set_context_hint(
                    self.ptr.as_ptr(),
                    ctx_ptr,
                    context.len(),
                    language_id,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "qwen3_asr_set_context_hint",
                    detail: last_bridge_error(),
                });
            }
            Ok(())
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (context, language_id);
            Err(VoxError::Inference {
                stage: "qwen3_asr_set_context_hint",
                detail: last_bridge_error(),
            })
        }
    }

    /// Decodes a complete mono PCM utterance using `Qwen3-ASR` mel + conv + audio transformer + KV-cached text decoder.
    pub fn decode(
        &mut self,
        pcm: &[f32],
        sample_rate_hz: u32,
        max_new_tokens: u32,
    ) -> VoxResult<DecodedTranscript> {
        #[cfg(not(target_os = "ios"))]
        {
            let mut view = ffi::VfTranscriptView::default();
            let pcm_ptr = if pcm.is_empty() {
                std::ptr::null()
            } else {
                pcm.as_ptr()
            };
            let rc = unsafe {
                ffi::vf_qwen3_asr_decode(
                    self.ptr.as_ptr(),
                    pcm_ptr,
                    pcm.len(),
                    sample_rate_hz,
                    max_new_tokens,
                    &mut view,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "qwen3_asr_decode",
                    detail: last_bridge_error(),
                });
            }
            Ok(unsafe { copy_transcript_view(&view) })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (pcm, sample_rate_hz, max_new_tokens);
            Err(VoxError::Inference {
                stage: "qwen3_asr_decode",
                detail: last_bridge_error(),
            })
        }
    }

    /// Decodes a complete mono PCM utterance without dictionary system-prompt context for hotword echo verification.
    pub fn decode_unbiased(
        &mut self,
        pcm: &[f32],
        sample_rate_hz: u32,
        max_new_tokens: u32,
    ) -> VoxResult<DecodedTranscript> {
        #[cfg(not(target_os = "ios"))]
        {
            let mut view = ffi::VfTranscriptView::default();
            let pcm_ptr = if pcm.is_empty() {
                std::ptr::null()
            } else {
                pcm.as_ptr()
            };
            let rc = unsafe {
                ffi::vf_qwen3_asr_decode_unbiased(
                    self.ptr.as_ptr(),
                    pcm_ptr,
                    pcm.len(),
                    sample_rate_hz,
                    max_new_tokens,
                    &mut view,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "qwen3_asr_decode_unbiased",
                    detail: last_bridge_error(),
                });
            }
            Ok(unsafe { copy_transcript_view(&view) })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (pcm, sample_rate_hz, max_new_tokens);
            Err(VoxError::Inference {
                stage: "qwen3_asr_decode_unbiased",
                detail: last_bridge_error(),
            })
        }
    }
}

/// Repairs upstream `pnnx` 2-GiB 1-byte padding and quantizes a BF16 `ncnn` decoder to `18=801` INT8.
pub fn quantize_bf16_decoder_to_wq801(
    in_param: &Path,
    in_bf16_bin: &Path,
    out_param: &Path,
    out_wq801_bin: &Path,
) -> VoxResult<()> {
    let c_in_p = path_to_cstring(in_param, "in_param")?;
    let c_in_b = path_to_cstring(in_bf16_bin, "in_bf16_bin")?;
    let c_out_p = path_to_cstring(out_param, "out_param")?;
    let c_out_b = path_to_cstring(out_wq801_bin, "out_wq801_bin")?;
    #[cfg(not(target_os = "ios"))]
    {
        let rc = unsafe {
            ffi::vf_ncnn_quantize_bf16_decoder_to_wq801(
                c_in_p.as_ptr(),
                c_in_b.as_ptr(),
                c_out_p.as_ptr(),
                c_out_b.as_ptr(),
            )
        };
        if rc != VF_NCNN_STATUS_OK {
            return Err(VoxError::ModelLoad {
                model_id: "qwen3-asr-1.7b-wq801".to_owned(),
                detail: last_bridge_error(),
            });
        }
        Ok(())
    }
    #[cfg(target_os = "ios")]
    {
        let _ = (c_in_p, c_in_b, c_out_p, c_out_b);
        Err(VoxError::ModelLoad {
            model_id: "qwen3-asr-1.7b-wq801".to_owned(),
            detail: last_bridge_error(),
        })
    }
}

impl Drop for SafeQwen3Asr {
    fn drop(&mut self) {
        #[cfg(not(target_os = "ios"))]
        unsafe {
            ffi::vf_qwen3_asr_destroy(self.ptr.as_ptr());
        }
    }
}

/// Owned generation output and timing telemetry returned by [`SafeSlmEngine::rewrite`].
#[derive(Debug, Clone, Default)]
pub struct SlmGenerationOutput {
    pub text: String,
    pub prompt_tokens: u32,
    pub generated_tokens: u32,
    pub prefill_us: u64,
    pub decode_us: u64,
}

struct RawSlmPtr(NonNull<ffi::VfSlmHandle>);

unsafe impl Send for RawSlmPtr {}

impl Drop for RawSlmPtr {
    fn drop(&mut self) {
        #[cfg(not(target_os = "ios"))]
        unsafe {
            ffi::vf_slm_destroy(self.0.as_ptr());
        }
    }
}

/// Thread-safe RAII wrapper around `vf_slm_handle_t` (`Qwen3-0.6B-INT8`, `Qwen3.5-2B-INT8`, and `Qwen3.5-4B-INT8` on `ncnn`).
pub struct SafeSlmEngine {
    inner: std::sync::Mutex<RawSlmPtr>,
}

impl SafeSlmEngine {
    /// Loads a `Qwen3` or `Qwen3.5` `ncnn` SLM bundle from `model_dir`, auto-enabling homophone correction on `>= 2B` models.
    pub fn load(model_dir: &Path, opt: ExecOptions) -> VoxResult<Self> {
        Self::load_with_options(model_dir, opt, false)
    }

    /// Loads a `Qwen3` or `Qwen3.5` `ncnn` SLM bundle from `model_dir` with an explicit homophone-correction prompt flag.
    pub fn load_with_options(
        model_dir: &Path,
        opt: ExecOptions,
        enable_homophone_correction: bool,
    ) -> VoxResult<Self> {
        let c_dir = path_to_cstring(model_dir, "qwen_slm_model_dir")?;
        let model_label = model_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("qwen-slm")
            .to_owned();
        #[cfg(not(target_os = "ios"))]
        {
            let cfg = ffi::VfSlmConfig {
                model_dir: c_dir.as_ptr(),
                opt: opt.to_ffi(),
                enable_homophone_correction: u8::from(enable_homophone_correction),
            };
            let mut handle: *mut ffi::VfSlmHandle = std::ptr::null_mut();
            let rc = unsafe { ffi::vf_slm_create(&cfg, &mut handle) };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::ModelLoad {
                    model_id: model_label,
                    detail: last_bridge_error(),
                });
            }
            let ptr = NonNull::new(handle).ok_or_else(|| VoxError::ModelLoad {
                model_id: model_label,
                detail: "vf_slm_create returned null handle".to_owned(),
            })?;
            Ok(Self {
                inner: std::sync::Mutex::new(RawSlmPtr(ptr)),
            })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (c_dir, opt, enable_homophone_correction);
            Err(VoxError::ModelLoad {
                model_id: model_label,
                detail: last_bridge_error(),
            })
        }
    }

    /// Runs non-thinking `Qwen3` / `Qwen3.5` polish, homophone correction, or `SelectedTextCommand` rewriting using frozen per-profile state snapshots.
    pub fn rewrite(
        &self,
        profile_tag: u32,
        raw_text: &str,
        selected_text: &str,
        max_new_tokens: u32,
        budget_ms: u64,
    ) -> VoxResult<SlmGenerationOutput> {
        #[cfg(not(target_os = "ios"))]
        {
            let guard = self.inner.lock().map_err(|_| VoxError::Inference {
                stage: "slm_rewrite_lock",
                detail: "SafeSlmEngine mutex poisoned".to_owned(),
            })?;
            let mut view = ffi::VfSlmView::default();
            let raw_ptr = if raw_text.is_empty() {
                std::ptr::null()
            } else {
                raw_text.as_ptr() as *const c_char
            };
            let sel_ptr = if selected_text.is_empty() {
                std::ptr::null()
            } else {
                selected_text.as_ptr() as *const c_char
            };
            let rc = unsafe {
                ffi::vf_slm_rewrite(
                    guard.0.as_ptr(),
                    profile_tag,
                    raw_ptr,
                    raw_text.len(),
                    sel_ptr,
                    selected_text.len(),
                    max_new_tokens,
                    budget_ms,
                    &mut view,
                )
            };
            if rc != VF_NCNN_STATUS_OK {
                return Err(VoxError::Inference {
                    stage: "slm_rewrite",
                    detail: last_bridge_error(),
                });
            }
            let text = if view.text_utf8.is_null() || view.text_len == 0 {
                String::new()
            } else {
                let bytes =
                    unsafe { slice::from_raw_parts(view.text_utf8 as *const u8, view.text_len) };
                String::from_utf8_lossy(bytes).trim().to_owned()
            };
            Ok(SlmGenerationOutput {
                text,
                prompt_tokens: view.prompt_tokens,
                generated_tokens: view.generated_tokens,
                prefill_us: view.prefill_us,
                decode_us: view.decode_us,
            })
        }
        #[cfg(target_os = "ios")]
        {
            let _ = (profile_tag, raw_text, selected_text, max_new_tokens, budget_ms);
            Err(VoxError::Inference {
                stage: "slm_rewrite",
                detail: last_bridge_error(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static HEAVY_NCNN_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn probe_ncnn_hardware_succeeds_on_host() {
        let hw = probe_ncnn_hardware().expect("probe_ncnn_hardware must succeed");
        assert!(hw.physical_big_cores >= 1);
        assert!(hw.logical_cores >= hw.physical_big_cores);
        assert!(hw.total_ram_mb >= 512);
        assert!(!hw.cpu_brand.is_empty());
    }

    #[test]
    fn qwen3_0_6b_int8_rewrites_selection_and_cleans_implicit_dictation_repairs() {
        let _serial = HEAVY_NCNN_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let slm_dir = manifest_dir.join("../../models/qwen3-0.6b-int8");
        if !slm_dir.join("qwen3_decoder.ncnn.bin").is_file() {
            return;
        }

        let hw = probe_ncnn_hardware().expect("probe hardware");
        let opt = ExecOptions {
            num_threads: hw.physical_big_cores.clamp(2, 8),
            use_vulkan_compute: false,
            vulkan_device_index: -1,
            use_fp16_packed: false,
            use_fp16_storage: false,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: false,
            use_mapped_model_loading: true,
        };

        let t_load = std::time::Instant::now();
        let engine = SafeSlmEngine::load(&slm_dir, opt).expect("load Qwen3-0.6B-INT8");
        let load_ms = t_load.elapsed().as_secs_f64() * 1_000.0;

        let out_bullets = engine
            .rewrite(
                VF_SLM_PROFILE_SELECTED_TEXT_COMMAND,
                "Translate this into three concise English bullet points",
                "我们这套语音输入法完全在本地运行，不需要配置任何大模型服务器。在苹果芯片上我们调用神经网络引擎加速，在 Linux 和 Windows 上我们用 ncnn 驱动显卡推理。",
                96,
                4_000,
            )
            .expect("rewrite zh to en bullets");
        println!(
            "[Qwen3 ncnn | load={load_ms:.1}ms] bullets (prompt={} gen={} prefill={:.1}ms decode={:.1}ms):\n{}",
            out_bullets.prompt_tokens,
            out_bullets.generated_tokens,
            out_bullets.prefill_us as f64 / 1_000.0,
            out_bullets.decode_us as f64 / 1_000.0,
            out_bullets.text
        );
        let bullets_low = out_bullets.text.to_lowercase();
        assert!(bullets_low.contains("local"));
        assert!(bullets_low.contains("ncnn"));
        assert!(!out_bullets.text.contains("<think>"));

        let out_unseen = engine
            .rewrite(
                VF_SLM_PROFILE_SELECTED_TEXT_COMMAND,
                "把这句话翻译成自然流畅的中文",
                "Please ship the release binary before Friday noon so the QA team can verify Wayland focus behavior.",
                64,
                4_000,
            )
            .expect("translate unseen English sentence to Chinese");
        println!(
            "[Qwen3 ncnn] unseen EN->ZH (gen={} prefill={:.1}ms decode={:.1}ms): {}",
            out_unseen.generated_tokens,
            out_unseen.prefill_us as f64 / 1_000.0,
            out_unseen.decode_us as f64 / 1_000.0,
            out_unseen.text
        );
        assert!(
            out_unseen.text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
            "expected Chinese translation, got {:?}",
            out_unseen.text
        );

        let mut repair_lat_ms = Vec::with_capacity(5);
        let mut last_repair = SlmGenerationOutput::default();
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            last_repair = engine
                .rewrite(
                    VF_SLM_PROFILE_CHAT_MESSAGING,
                    "呃我们明天下午三点开会吧，不对改成周四上午十点在305会议室",
                    "",
                    48,
                    3_000,
                )
                .expect("clean implicit repair");
            repair_lat_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
        }
        repair_lat_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "[Qwen3 ncnn N=5] implicit repair median={:.1}ms (range {:.1}..{:.1}ms, gen={}, decode_tps={:.1}): {}",
            repair_lat_ms[2],
            repair_lat_ms[0],
            repair_lat_ms[4],
            last_repair.generated_tokens,
            if last_repair.decode_us > 0 {
                (last_repair.generated_tokens.saturating_sub(1) as f64)
                    / (last_repair.decode_us as f64 / 1_000_000.0)
            } else {
                0.0
            },
            last_repair.text
        );
        assert!(last_repair.text.contains("305"));
    }

    #[test]
    fn qwen35_2b_int8_corrects_homophones_and_preserves_speaker_pronouns() {
        let _serial = HEAVY_NCNN_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let slm_dir = manifest_dir.join("../../models/qwen3.5-2b-int8");
        if !slm_dir.join("qwen3.5_2b_decoder.ncnn.bin").is_file() {
            return;
        }

        let hw = probe_ncnn_hardware().expect("probe hardware");
        let opt = ExecOptions {
            num_threads: hw.physical_big_cores.clamp(4, 8),
            use_vulkan_compute: false,
            vulkan_device_index: -1,
            use_fp16_packed: false,
            use_fp16_storage: false,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: false,
            use_mapped_model_loading: true,
        };

        let t_load = std::time::Instant::now();
        let engine =
            SafeSlmEngine::load_with_options(&slm_dir, opt, true).expect("load Qwen3.5-2B-INT8");
        let load_ms = t_load.elapsed().as_secs_f64() * 1_000.0;

        let out = engine
            .rewrite(
                VF_SLM_PROFILE_CHAT_MESSAGING,
                "嗯麻烦帮我测试一下不同语音磨型的识别校果，顺便把借口文档推到给特哈布上",
                "",
                64,
                8_000,
            )
            .expect("qwen3.5-2b homophone rewrite");
        println!(
            "[Qwen3.5-2B ncnn | load={load_ms:.1}ms] prompt={} gen={} prefill={:.1}ms decode={:.1}ms text={}",
            out.prompt_tokens,
            out.generated_tokens,
            out.prefill_us as f64 / 1_000.0,
            out.decode_us as f64 / 1_000.0,
            out.text
        );
        assert!(!out.text.is_empty());
        assert!(!out.text.contains("<think>"));
        assert!(
            out.text.contains("模型"),
            "expected 磨型->模型 in {:?}",
            out.text
        );
        assert!(
            out.text.contains("效果"),
            "expected 校果->效果 in {:?}",
            out.text
        );
        assert!(
            out.text.contains("接口文档"),
            "expected 借口文档->接口文档 in {:?}",
            out.text
        );
        assert!(
            out.text.contains("帮我") && !out.text.contains("帮你"),
            "expected speaker pronoun 帮我 preserved in {:?}",
            out.text
        );
    }
}
