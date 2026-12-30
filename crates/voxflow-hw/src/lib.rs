#![forbid(unsafe_code)]

//! Silent zero-config hardware capability auto-profiler (`HardwareCapabilities` -> `RuntimeProfile`)
//! and zero-configuration model bundle discovery.

use std::env;
use std::path::{Path, PathBuf};

pub use voxflow_types::{
    AppleAneCaps, ComputeBackend, CpuArch, HardwareCapabilities, HardwareTier, PlatformOs,
    RuntimeProfile, SimdFeatures, VoxError, VoxResult, VulkanDeviceType, VulkanGpuCaps,
};

/// Environment variable allowing CI suites to execute Vulkan compute shaders on Mesa Lavapipe.
pub const ENV_TEST_SOFTWARE_VULKAN: &str = "VOXFLOW_TEST_SOFTWARE_VULKAN";

/// Environment variable overriding the zero-config model bundle root directory.
pub const ENV_MODELS_DIR: &str = "VOXFLOW_MODELS_DIR";

/// Returns true when `VOXFLOW_TEST_SOFTWARE_VULKAN=1` (or `true`) is active in the environment.
pub fn software_vulkan_test_mode_enabled() -> bool {
    env::var(ENV_TEST_SOFTWARE_VULKAN)
        .map(|v| {
            let trimmed = v.trim();
            trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false)
}

const fn current_platform_os() -> PlatformOs {
    if cfg!(target_os = "windows") {
        PlatformOs::Windows
    } else if cfg!(target_os = "macos") {
        PlatformOs::MacOs
    } else if cfg!(target_os = "ios") {
        PlatformOs::Ios
    } else {
        PlatformOs::Linux
    }
}

const fn current_cpu_arch() -> CpuArch {
    if cfg!(target_arch = "x86_64") {
        CpuArch::X86_64
    } else if cfg!(target_arch = "aarch64") {
        CpuArch::Aarch64
    } else {
        CpuArch::Other
    }
}

/// Parses an Apple Silicon chip identifier (e.g. `"Apple M3 Max"`, `"A16 Bionic"`, `"iPhone15,2"`)
/// into [`AppleAneCaps`], including the A16 CoreML INT8 Conformer erratum (`FluidAudio #828`).
pub fn classify_apple_silicon_chip(chip_brand: &str, supports_mlstate_kv_cache: bool) -> Option<AppleAneCaps> {
    let upper = chip_brand.to_ascii_uppercase();
    let is_a16 = upper.contains("A16")
        || upper.contains("IPHONE15,2")
        || upper.contains("IPHONE15,3")
        || upper.contains("IPHONE15,4")
        || upper.contains("IPHONE15,5");

    let estimated_tops = if upper.contains("M4") || upper.contains("M5") || upper.contains("A17") || upper.contains("A18") || upper.contains("A19") {
        38
    } else if upper.contains("M3")
        || upper.contains("APPLE SILICON")
        || upper.contains("APPLE VIRTUAL")
        || upper.contains("VIRTUALMAC")
    {
        18
    } else if upper.contains("M2") || is_a16 || upper.contains("A15") {
        16
    } else if upper.contains("M1") || upper.contains("A14") {
        11
    } else {
        return None;
    };

    let ane_cores = if upper.contains("ULTRA") { 32 } else { 16 };

    Some(AppleAneCaps {
        chip_name: chip_brand.trim().to_owned(),
        ane_cores,
        estimated_tops,
        // Apple A16 CoreML planner fails MLModel.load with plan error -14 on linear INT8 Conformer
        // encoders across all compute units (FluidAudio #828); force FP16/LUT6 ASR weights on A16.
        requires_a16_fp16_asr_workaround: is_a16,
        supports_mlstate_kv_cache,
    })
}

/// Extension methods enabling `HardwareCapabilities::probe()` directly on the shared domain struct.
pub trait HardwareCapabilitiesExt {
    /// Executes a silent `< 8 ms` host CPU, SIMD, memory, and Vulkan capability audit.
    fn probe() -> VoxResult<HardwareCapabilities>;
}

impl HardwareCapabilitiesExt for HardwareCapabilities {
    fn probe() -> VoxResult<HardwareCapabilities> {
        probe_hardware()
    }
}

/// Extension methods enabling `RuntimeProfile::auto_select(&caps)` directly on the shared domain struct.
pub trait RuntimeProfileExt {
    /// Resolves the optimal zero-config [`RuntimeProfile`] from [`HardwareCapabilities`], honoring
    /// `VOXFLOW_TEST_SOFTWARE_VULKAN=1` when set.
    fn auto_select(caps: &HardwareCapabilities) -> RuntimeProfile;

    /// Resolves the optimal [`RuntimeProfile`] with an explicit software-Vulkan test override flag.
    fn auto_select_with_options(
        caps: &HardwareCapabilities,
        allow_software_vulkan: bool,
    ) -> RuntimeProfile;
}

impl RuntimeProfileExt for RuntimeProfile {
    fn auto_select(caps: &HardwareCapabilities) -> RuntimeProfile {
        select_runtime_profile(caps)
    }

    fn auto_select_with_options(
        caps: &HardwareCapabilities,
        allow_software_vulkan: bool,
    ) -> RuntimeProfile {
        select_runtime_profile_with_options(caps, allow_software_vulkan)
    }
}

/// Probes the current machine's CPU topology, SIMD ISA extensions, memory, and Vulkan devices.
pub fn probe_hardware() -> VoxResult<HardwareCapabilities> {
    let os = current_platform_os();
    let arch = current_cpu_arch();

    #[cfg(not(target_os = "ios"))]
    {
        let probed = voxflow_ncnn_sys::probe_ncnn_hardware()?;
        let apple_ane = if os == PlatformOs::MacOs && arch == CpuArch::Aarch64 {
            classify_apple_silicon_chip(&probed.cpu_brand, true)
                .or_else(|| classify_apple_silicon_chip("Apple Silicon", true))
        } else {
            None
        };
        Ok(HardwareCapabilities {
            os,
            arch,
            cpu_brand: probed.cpu_brand,
            physical_big_cores: probed.physical_big_cores,
            logical_cores: probed.logical_cores,
            total_ram_mb: probed.total_ram_mb,
            available_ram_mb: probed.available_ram_mb,
            simd: probed.simd,
            vulkan_devices: probed.vulkan_devices,
            apple_ane,
        })
    }

    #[cfg(target_os = "ios")]
    {
        let logical = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(4);
        let chip = if arch == CpuArch::Aarch64 {
            "Apple A17 Pro"
        } else {
            "Intel x86_64 iOS Sim"
        };
        let apple_ane = if arch == CpuArch::Aarch64 {
            classify_apple_silicon_chip(chip, true)
        } else {
            None
        };
        Ok(HardwareCapabilities {
            os,
            arch,
            cpu_brand: chip.to_owned(),
            physical_big_cores: (logical / 2).max(2),
            logical_cores: logical,
            total_ram_mb: 8_192,
            available_ram_mb: 4_096,
            simd: SimdFeatures {
                neon: arch == CpuArch::Aarch64,
                neon_fp16: arch == CpuArch::Aarch64,
                neon_dotprod: arch == CpuArch::Aarch64,
                ..SimdFeatures::default()
            },
            vulkan_devices: Vec::new(),
            apple_ane,
        })
    }
}

/// Selects the optimal zero-config [`RuntimeProfile`] for `caps`, checking
/// `VOXFLOW_TEST_SOFTWARE_VULKAN=1` for CI software-Vulkan shader verification.
pub fn select_runtime_profile(caps: &HardwareCapabilities) -> RuntimeProfile {
    select_runtime_profile_with_options(caps, software_vulkan_test_mode_enabled())
}

/// Deterministic 7-tier classifier mapping [`HardwareCapabilities`] to [`RuntimeProfile`].
pub fn select_runtime_profile_with_options(
    caps: &HardwareCapabilities,
    allow_software_vulkan: bool,
) -> RuntimeProfile {
    let p_cores = caps.physical_big_cores.max(1);

    if caps.os == PlatformOs::MacOs {
        if let Some(ane) = &caps.apple_ane {
            if caps.total_ram_mb >= 7_500 {
                let use_int8 = !ane.requires_a16_fp16_asr_workaround;
                return RuntimeProfile {
                    tier: HardwareTier::S1AppleMacAne,
                    backend: ComputeBackend::CoreMlAne,
                    streaming_threads: p_cores.clamp(2, 4),
                    batch_threads: p_cores.clamp(4, 8),
                    use_fp16_packed: true,
                    use_fp16_storage: true,
                    use_fp16_arithmetic: false,
                    use_int8_inference: use_int8,
                    use_cooperative_matrix: false,
                    use_mapped_model_loading: true,
                    enable_tier2_tagger: true,
                    enable_tier3_slm: true,
                    streaming_model_id: String::new(),
                    final_model_id: if use_int8 {
                        "sense-voice-small-coreml".to_owned()
                    } else {
                        "sense-voice-small-coreml-fp16".to_owned()
                    },
                    slm_model_id: Some("qwen3-0.6b-lut6-ane".to_owned()),
                };
            }
        }
    }

    if caps.os == PlatformOs::Ios {
        if let Some(ane) = &caps.apple_ane {
            let use_int8 = !ane.requires_a16_fp16_asr_workaround;
            let allow_slm = caps.total_ram_mb >= 5_500;
            return RuntimeProfile {
                tier: HardwareTier::S2AppleIosAne,
                backend: ComputeBackend::CoreMlAne,
                streaming_threads: 2,
                batch_threads: 2,
                use_fp16_packed: true,
                use_fp16_storage: true,
                use_fp16_arithmetic: false,
                use_int8_inference: use_int8,
                use_cooperative_matrix: false,
                use_mapped_model_loading: true,
                enable_tier2_tagger: true,
                enable_tier3_slm: allow_slm,
                streaming_model_id: String::new(),
                final_model_id: if use_int8 {
                    "sense-voice-small-coreml".to_owned()
                } else {
                    "sense-voice-small-coreml-fp16".to_owned()
                },
                slm_model_id: if allow_slm {
                    Some("smollm2-360m-int4-ane".to_owned())
                } else {
                    None
                },
            };
        }
    }

    let usable_gpus: Vec<&VulkanGpuCaps> = caps
        .vulkan_devices
        .iter()
        .filter(|g| g.device_type.is_usable_accelerator(allow_software_vulkan))
        .collect();

    if let Some(dgpu) = usable_gpus
        .iter()
        .copied()
        .filter(|g| {
            g.device_type == VulkanDeviceType::Discrete && g.vram_mb >= 2_000 && g.rough_score >= 50
        })
        .max_by_key(|g| g.rough_score)
    {
        return RuntimeProfile {
            tier: HardwareTier::ADiscreteVulkan,
            backend: ComputeBackend::NcnnVulkan {
                device_index: dgpu.device_index,
            },
            streaming_threads: 2,
            batch_threads: 2,
            use_fp16_packed: dgpu.fp16_packed,
            use_fp16_storage: dgpu.fp16_storage,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: dgpu.cooperative_matrix,
            use_mapped_model_loading: true,
            enable_tier2_tagger: true,
            enable_tier3_slm: true,
            streaming_model_id: String::new(),
            final_model_id: "sense-voice-fp16".to_owned(),
            slm_model_id: Some("qwen3-0.6b-int8".to_owned()),
        };
    }

    if let Some(igpu) = usable_gpus
        .iter()
        .copied()
        .filter(|g| {
            g.device_type == VulkanDeviceType::Integrated
                && g.fp16_packed
                && caps.total_ram_mb >= 11_500
                && g.rough_score >= 20
        })
        .max_by_key(|g| g.rough_score)
    {
        let cpu_threads = p_cores.saturating_sub(1).clamp(2, 6);
        return RuntimeProfile {
            tier: HardwareTier::BHybridIntegratedVulkan,
            backend: ComputeBackend::NcnnHybridVulkanCpu {
                device_index: igpu.device_index,
            },
            streaming_threads: cpu_threads,
            batch_threads: cpu_threads,
            use_fp16_packed: true,
            use_fp16_storage: igpu.fp16_storage,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: igpu.cooperative_matrix,
            use_mapped_model_loading: true,
            enable_tier2_tagger: true,
            enable_tier3_slm: true,
            streaming_model_id: String::new(),
            final_model_id: "sense-voice-int8".to_owned(),
            slm_model_id: Some("qwen3-0.6b-int8".to_owned()),
        };
    }

    if allow_software_vulkan {
        if let Some(sw_gpu) = usable_gpus
            .iter()
            .copied()
            .find(|g| g.device_type == VulkanDeviceType::CpuSoftware)
        {
            let threads = p_cores.clamp(2, 4);
            return RuntimeProfile {
                tier: HardwareTier::BHybridIntegratedVulkan,
                backend: ComputeBackend::NcnnVulkan {
                    device_index: sw_gpu.device_index,
                },
                streaming_threads: threads,
                batch_threads: threads,
                use_fp16_packed: sw_gpu.fp16_packed,
                use_fp16_storage: sw_gpu.fp16_storage,
                use_fp16_arithmetic: false,
                use_int8_inference: true,
                use_cooperative_matrix: sw_gpu.cooperative_matrix,
                use_mapped_model_loading: true,
                enable_tier2_tagger: true,
                enable_tier3_slm: true,
                streaming_model_id: String::new(),
                final_model_id: "sense-voice-int8".to_owned(),
                slm_model_id: Some("qwen3-0.6b-int8".to_owned()),
            };
        }
    }

    let legacy_x86_no_avx2 = caps.arch == CpuArch::X86_64
        && !caps.simd.avx2
        && !caps.simd.has_high_throughput_int8_or_fp16();
    if p_cores <= 2 || caps.available_ram_mb < 2_500 || legacy_x86_no_avx2 {
        let threads = p_cores.clamp(1, 2);
        return RuntimeProfile {
            tier: HardwareTier::ELowResourceCpu,
            backend: ComputeBackend::NcnnCpuSimd,
            streaming_threads: threads,
            batch_threads: threads,
            use_fp16_packed: false,
            use_fp16_storage: false,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: false,
            use_mapped_model_loading: true,
            enable_tier2_tagger: false,
            enable_tier3_slm: false,
            streaming_model_id: String::new(),
            final_model_id: "sense-voice-int8".to_owned(),
            slm_model_id: None,
        };
    }

    let is_tier_c_simd =
        caps.simd.has_high_throughput_int8_or_fp16() || (p_cores >= 6 && caps.simd.avx_vnni);
    if is_tier_c_simd {
        let has_native_fp16 = caps.simd.avx512_fp16 || caps.simd.neon_fp16;
        let allow_slm = caps.total_ram_mb >= 7_500;
        return RuntimeProfile {
            tier: HardwareTier::CHighSimdCpu,
            backend: ComputeBackend::NcnnCpuSimd,
            streaming_threads: p_cores.min(4),
            batch_threads: p_cores.clamp(4, 8),
            use_fp16_packed: has_native_fp16,
            use_fp16_storage: has_native_fp16,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: false,
            use_mapped_model_loading: true,
            enable_tier2_tagger: true,
            enable_tier3_slm: allow_slm,
            streaming_model_id: String::new(),
            final_model_id: "sense-voice-int8".to_owned(),
            slm_model_id: allow_slm.then(|| "qwen3-0.6b-int8".to_owned()),
        };
    }

    if p_cores >= 4 && caps.simd.has_mainstream_simd() && caps.total_ram_mb >= 7_500 {
        return RuntimeProfile {
            tier: HardwareTier::DMainstreamSimdCpu,
            backend: ComputeBackend::NcnnCpuSimd,
            streaming_threads: p_cores.min(3),
            batch_threads: p_cores.min(4),
            use_fp16_packed: false,
            use_fp16_storage: false,
            use_fp16_arithmetic: false,
            use_int8_inference: true,
            use_cooperative_matrix: false,
            use_mapped_model_loading: true,
            enable_tier2_tagger: true,
            enable_tier3_slm: false,
            streaming_model_id: String::new(),
            final_model_id: "sense-voice-int8".to_owned(),
            slm_model_id: None,
        };
    }

    let threads = p_cores.clamp(1, 2);
    RuntimeProfile {
        tier: HardwareTier::ELowResourceCpu,
        backend: ComputeBackend::NcnnCpuSimd,
        streaming_threads: threads,
        batch_threads: threads,
        use_fp16_packed: false,
        use_fp16_storage: false,
        use_fp16_arithmetic: false,
        use_int8_inference: true,
        use_cooperative_matrix: false,
        use_mapped_model_loading: true,
        enable_tier2_tagger: false,
        enable_tier3_slm: false,
        streaming_model_id: String::new(),
        final_model_id: "sense-voice-int8".to_owned(),
        slm_model_id: None,
    }
}

/// Probes host hardware and selects the zero-config [`RuntimeProfile`] in one call.
pub fn auto_profile() -> VoxResult<(HardwareCapabilities, RuntimeProfile)> {
    let caps = probe_hardware()?;
    let profile = select_runtime_profile(&caps);
    Ok((caps, profile))
}

fn is_valid_models_dir(candidate: &Path) -> bool {
    candidate.is_dir()
        && (candidate.join("silero-vad/silero.ncnn.param").is_file()
            || candidate.join("sense-voice-int8/model.ncnn.param").is_file()
            || candidate
                .join("streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param")
                .is_file()
            || candidate.join("qwen3-asr-0.6b-int8/model.json").is_file()
            || candidate.join("qwen3-asr-1.7b-int8/model.json").is_file())
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).and_then(|val| {
        if val.is_empty() {
            None
        } else {
            Some(PathBuf::from(val))
        }
    })
}

/// Environment and filesystem roots inspected by zero-config model bundle discovery.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModelDiscoveryInputs<'a> {
    pub env_models_dir: Option<&'a Path>,
    pub current_dir: Option<&'a Path>,
    pub current_exe: Option<&'a Path>,
    pub local_app_data: Option<&'a Path>,
    pub xdg_data_home: Option<&'a Path>,
    pub home_dir: Option<&'a Path>,
    pub system_app_support: Option<&'a Path>,
}

/// Resolves the zero-config model bundle directory across standalone archives, Linux XDG, Windows `LOCALAPPDATA`, and macOS Application Support.
pub fn discover_models_dir_from(inputs: ModelDiscoveryInputs<'_>) -> VoxResult<PathBuf> {
    let mut searched = Vec::new();

    if let Some(env_dir) = inputs.env_models_dir {
        if !env_dir.as_os_str().is_empty() {
            if is_valid_models_dir(env_dir) {
                return Ok(env_dir.to_path_buf());
            }
            searched.push(env_dir.to_path_buf());
        }
    }

    let mut candidates = Vec::with_capacity(14);

    if let Some(home) = inputs.home_dir {
        if !home.as_os_str().is_empty() {
            candidates.push(
                home.join("Library")
                    .join("Application Support")
                    .join("VoxFlow")
                    .join("models"),
            );
        }
    }

    if let Some(sys_support) = inputs.system_app_support {
        if !sys_support.as_os_str().is_empty() {
            candidates.push(sys_support.join("VoxFlow").join("models"));
        }
    }

    if let Some(exe) = inputs.current_exe {
        if let Some(exe_dir) = exe.parent() {
            if !exe_dir.as_os_str().is_empty() {
                candidates.push(exe_dir.join("models"));
                candidates.push(exe_dir.join("..").join("models"));
                candidates.push(exe_dir.join("..").join("Resources").join("models"));
                candidates.push(
                    exe_dir
                        .join("..")
                        .join("..")
                        .join("Resources")
                        .join("models"),
                );
                candidates.push(exe_dir.join("..").join("share").join("voxflow").join("models"));
            }
        }
    }

    if let Some(local_app_data) = inputs.local_app_data {
        if !local_app_data.as_os_str().is_empty() {
            candidates.push(local_app_data.join("VoxFlow").join("models"));
        }
    }

    if let Some(xdg_data) = inputs.xdg_data_home {
        if !xdg_data.as_os_str().is_empty() {
            candidates.push(xdg_data.join("voxflow").join("models"));
        }
    }

    if let Some(home) = inputs.home_dir {
        if !home.as_os_str().is_empty() {
            candidates.push(home.join(".local").join("share").join("voxflow").join("models"));
            candidates.push(
                home.join("AppData")
                    .join("Local")
                    .join("VoxFlow")
                    .join("models"),
            );
        }
    }

    if let Some(cwd) = inputs.current_dir {
        if !cwd.as_os_str().is_empty() {
            candidates.push(cwd.join("models"));
        }
    }

    for candidate in candidates {
        if is_valid_models_dir(&candidate) {
            return Ok(candidate);
        }
        searched.push(candidate);
    }

    if let Some(cwd) = inputs.current_dir {
        let mut anc = cwd.parent();
        while let Some(dir) = anc {
            let candidate = dir.join("models");
            if is_valid_models_dir(&candidate) {
                return Ok(candidate);
            }
            anc = dir.parent();
        }
    }

    let formatted: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
    Err(VoxError::ModelLoad {
        model_id: "voxflow-models-root".to_owned(),
        detail: format!("no valid models directory found in [{}]", formatted.join(", ")),
    })
}

/// Pure testable model-directory resolver accepting basic environment, working directory, executable, and home paths.
pub fn discover_models_dir_with_inputs(
    env_models_dir: Option<&Path>,
    current_dir: Option<&Path>,
    current_exe: Option<&Path>,
    home_dir: Option<&Path>,
) -> VoxResult<PathBuf> {
    discover_models_dir_from(ModelDiscoveryInputs {
        env_models_dir,
        current_dir,
        current_exe,
        local_app_data: None,
        xdg_data_home: None,
        home_dir,
        system_app_support: None,
    })
}

/// Auto-discovers the local VoxFlow `models/` directory with zero user configuration.
pub fn discover_models_dir() -> VoxResult<PathBuf> {
    let env_dir = non_empty_env_path(ENV_MODELS_DIR);
    let cwd = env::current_dir().ok();
    let exe = env::current_exe().ok();
    let local_app_data = non_empty_env_path("LOCALAPPDATA");
    let xdg_data_home = non_empty_env_path("XDG_DATA_HOME");
    let home = non_empty_env_path("HOME").or_else(|| non_empty_env_path("USERPROFILE"));
    let sys_support = if cfg!(target_os = "macos") {
        Some(Path::new("/Library/Application Support"))
    } else {
        None
    };

    discover_models_dir_from(ModelDiscoveryInputs {
        env_models_dir: env_dir.as_deref(),
        current_dir: cwd.as_deref(),
        current_exe: exe.as_deref(),
        local_app_data: local_app_data.as_deref(),
        xdg_data_home: xdg_data_home.as_deref(),
        home_dir: home.as_deref(),
        system_app_support: sys_support,
    })
}

/// Resolved file paths for Stage-0 Silero VAD, Path-A Streaming Zipformer, Path-B SenseVoice, and Tier-3 Qwen3-0.6B-INT8 SLM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelBundlePaths {
    pub models_root: PathBuf,
    pub silero_vad_param: PathBuf,
    pub silero_vad_bin: PathBuf,
    pub sense_voice_param: PathBuf,
    pub sense_voice_bin: PathBuf,
    pub sense_voice_tokens: PathBuf,
    pub zipformer_encoder_param: PathBuf,
    pub zipformer_encoder_bin: PathBuf,
    pub zipformer_decoder_param: PathBuf,
    pub zipformer_decoder_bin: PathBuf,
    pub zipformer_joiner_param: PathBuf,
    pub zipformer_joiner_bin: PathBuf,
    pub zipformer_tokens: PathBuf,
    pub qwen3_slm_dir: PathBuf,
}

impl ModelBundlePaths {
    /// Resolves bundle file paths under `models_root` for the given [`RuntimeProfile`],
    /// gracefully falling back to installed INT8/small packs when optional FP16/large packs are absent.
    pub fn resolve(models_root: &Path, profile: &RuntimeProfile) -> Self {
        let silero_dir = models_root.join("silero-vad");

        let preferred_sv = models_root.join(&profile.final_model_id);
        let sv_dir = if preferred_sv.join("model.ncnn.param").is_file() {
            preferred_sv
        } else {
            models_root.join("sense-voice-int8")
        };

        let zf_dir = if !profile.streaming_model_id.is_empty()
            && models_root
                .join(&profile.streaming_model_id)
                .join("encoder_jit_trace-pnnx.ncnn.param")
                .is_file()
        {
            models_root.join(&profile.streaming_model_id)
        } else {
            models_root.join("streaming-zipformer-small")
        };

        let qwen3_slm_dir = profile
            .slm_model_id
            .as_deref()
            .map(|id| models_root.join(id))
            .filter(|dir| dir.join("qwen3_decoder.ncnn.bin").is_file())
            .unwrap_or_else(|| models_root.join("qwen3-0.6b-int8"));

        Self {
            models_root: models_root.to_path_buf(),
            silero_vad_param: silero_dir.join("silero.ncnn.param"),
            silero_vad_bin: silero_dir.join("silero.ncnn.bin"),
            sense_voice_param: sv_dir.join("model.ncnn.param"),
            sense_voice_bin: sv_dir.join("model.ncnn.bin"),
            sense_voice_tokens: sv_dir.join("tokens.txt"),
            zipformer_encoder_param: zf_dir.join("encoder_jit_trace-pnnx.ncnn.param"),
            zipformer_encoder_bin: zf_dir.join("encoder_jit_trace-pnnx.ncnn.bin"),
            zipformer_decoder_param: zf_dir.join("decoder_jit_trace-pnnx.ncnn.param"),
            zipformer_decoder_bin: zf_dir.join("decoder_jit_trace-pnnx.ncnn.bin"),
            zipformer_joiner_param: zf_dir.join("joiner_jit_trace-pnnx.ncnn.param"),
            zipformer_joiner_bin: zf_dir.join("joiner_jit_trace-pnnx.ncnn.bin"),
            zipformer_tokens: zf_dir.join("tokens.txt"),
            qwen3_slm_dir,
        }
    }

    /// Returns `true` when all optional `StreamingZipformer` `ncnn` files exist on disk.
    pub fn has_streaming_zipformer(&self) -> bool {
        self.zipformer_encoder_param.is_file()
            && self.zipformer_encoder_bin.is_file()
            && self.zipformer_decoder_param.is_file()
            && self.zipformer_decoder_bin.is_file()
            && self.zipformer_joiner_param.is_file()
            && self.zipformer_joiner_bin.is_file()
            && self.zipformer_tokens.is_file()
    }

    /// Returns `true` when all required `Qwen3-0.6B-INT8` `ncnn` files exist on disk.
    pub fn has_qwen3_slm(&self) -> bool {
        Self::is_valid_qwen_slm_dir(&self.qwen3_slm_dir, "qwen3")
    }

    /// Returns the `models/qwen3-asr-0.6b-int8` bundle directory path.
    pub fn qwen3_asr_0_6b_dir(&self) -> PathBuf {
        self.models_root.join("qwen3-asr-0.6b-int8")
    }

    /// Returns the `models/qwen3-asr-1.7b-int8` bundle directory path.
    pub fn qwen3_asr_1_7b_dir(&self) -> PathBuf {
        self.models_root.join("qwen3-asr-1.7b-int8")
    }

    /// Returns the `models/qwen3.5-2b-int8` bundle directory path.
    pub fn qwen35_2b_slm_dir(&self) -> PathBuf {
        self.models_root.join("qwen3.5-2b-int8")
    }

    /// Returns the `models/qwen3.5-4b-int8` bundle directory path.
    pub fn qwen35_4b_slm_dir(&self) -> PathBuf {
        self.models_root.join("qwen3.5-4b-int8")
    }

    /// Returns `true` when all required `Qwen3-ASR-0.6B-INT8` `ncnn` files exist on disk.
    pub fn has_qwen3_asr_0_6b(&self) -> bool {
        Self::is_valid_qwen3_asr_dir(&self.qwen3_asr_0_6b_dir())
    }

    /// Returns `true` when all required `Qwen3-ASR-1.7B-INT8` `ncnn` files exist on disk.
    pub fn has_qwen3_asr_1_7b(&self) -> bool {
        Self::is_valid_qwen3_asr_dir(&self.qwen3_asr_1_7b_dir())
    }

    /// Returns `true` when all required `Qwen3.5-2B-INT8` `ncnn` files exist on disk.
    pub fn has_qwen35_2b_slm(&self) -> bool {
        Self::is_valid_qwen_slm_dir(&self.qwen35_2b_slm_dir(), "qwen3.5_2b")
    }

    /// Returns `true` when all required `Qwen3.5-4B-INT8` `ncnn` files exist on disk.
    pub fn has_qwen35_4b_slm(&self) -> bool {
        Self::is_valid_qwen_slm_dir(&self.qwen35_4b_slm_dir(), "qwen3.5_4b")
    }

    /// Checks whether `dir` contains a complete `Qwen3-ASR` (`0.6B` or `1.7B`) `ncnn` bundle.
    pub fn is_valid_qwen3_asr_dir(dir: &Path) -> bool {
        dir.join("model.json").is_file()
            && dir.join("vocab.txt").is_file()
            && dir.join("merges.txt").is_file()
            && dir.join("qwen3_asr_mel.ncnn.param").is_file()
            && dir.join("qwen3_asr_mel.ncnn.bin").is_file()
            && dir.join("qwen3_asr_audio_conv.ncnn.param").is_file()
            && dir.join("qwen3_asr_audio_conv.ncnn.bin").is_file()
            && dir.join("qwen3_asr_audio_encoder.ncnn.param").is_file()
            && dir.join("qwen3_asr_audio_encoder.ncnn.bin").is_file()
            && dir.join("qwen3_asr_text_embed.ncnn.bin").is_file()
            && dir.join("qwen3_asr_decoder.ncnn.param").is_file()
            && dir.join("qwen3_asr_decoder.ncnn.bin").is_file()
    }

    /// Checks whether `dir` contains a complete `Qwen3` / `Qwen3.5` `ncnn` SLM bundle for `stem`.
    pub fn is_valid_qwen_slm_dir(dir: &Path, stem: &str) -> bool {
        dir.join(format!("{stem}_decoder.ncnn.param")).is_file()
            && dir.join(format!("{stem}_decoder.ncnn.bin")).is_file()
            && dir.join(format!("{stem}_embed_token.ncnn.bin")).is_file()
            && dir.join("vocab.txt").is_file()
            && dir.join("merges.txt").is_file()
    }

    /// Auto-discovers `models/` and resolves all model files for `profile`.
    pub fn auto_discover(profile: &RuntimeProfile) -> VoxResult<Self> {
        let root = discover_models_dir()?;
        Ok(Self::resolve(&root, profile))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_base_caps() -> HardwareCapabilities {
        HardwareCapabilities {
            os: PlatformOs::Linux,
            arch: CpuArch::X86_64,
            cpu_brand: "Test CPU".to_owned(),
            physical_big_cores: 4,
            logical_cores: 8,
            total_ram_mb: 16_384,
            available_ram_mb: 12_000,
            simd: SimdFeatures {
                sse4_2: true,
                avx2: true,
                fma: true,
                f16c: true,
                ..SimdFeatures::default()
            },
            vulkan_devices: Vec::new(),
            apple_ane: None,
        }
    }

    #[test]
    fn host_probe_selects_valid_production_tier_and_rejects_software_vulkan() {
        let caps = HardwareCapabilities::probe().expect("live hardware probe must succeed");
        println!("Probed host capabilities: {caps:?}");

        assert!(!caps.cpu_brand.trim().is_empty());
        assert!(caps.physical_big_cores >= 1);
        assert!(caps.logical_cores >= caps.physical_big_cores);
        assert!(caps.total_ram_mb >= 1_024);

        let prod_profile = RuntimeProfile::auto_select_with_options(&caps, false);
        assert!(!prod_profile.use_fp16_arithmetic);
        if let ComputeBackend::NcnnVulkan { device_index }
        | ComputeBackend::NcnnHybridVulkanCpu { device_index } = prod_profile.backend
        {
            let selected_is_software = caps
                .vulkan_devices
                .iter()
                .any(|g| g.device_index == device_index && g.device_type == VulkanDeviceType::CpuSoftware);
            assert!(
                !selected_is_software,
                "production RuntimeProfile must never select CpuSoftware Vulkan device"
            );
        }

        if caps.os == PlatformOs::MacOs && caps.arch == CpuArch::Aarch64 && caps.total_ram_mb >= 7_500 {
            assert_eq!(prod_profile.tier, HardwareTier::S1AppleMacAne);
            assert_eq!(prod_profile.backend, ComputeBackend::CoreMlAne);
        }

        let mut xeon_lavapipe = sample_base_caps();
        xeon_lavapipe.physical_big_cores = 8;
        xeon_lavapipe.logical_cores = 16;
        xeon_lavapipe.simd.avx512f = true;
        xeon_lavapipe.simd.avx512_vnni = true;
        xeon_lavapipe.vulkan_devices.push(VulkanGpuCaps {
            device_index: 0,
            device_name: "llvmpipe (LLVM 19.1.1, 256 bits)".to_owned(),
            vendor_id: 0x10005,
            device_type: VulkanDeviceType::CpuSoftware,
            rough_score: 10,
            vram_mb: 16_384,
            fp16_packed: true,
            fp16_storage: true,
            fp16_arithmetic: false,
            int8_packed: true,
            int8_storage: true,
            int8_arithmetic: true,
            bf16_packed: false,
            cooperative_matrix: false,
        });

        let xeon_prod = RuntimeProfile::auto_select_with_options(&xeon_lavapipe, false);
        assert_eq!(xeon_prod.tier, HardwareTier::CHighSimdCpu);
        assert_eq!(xeon_prod.backend, ComputeBackend::NcnnCpuSimd);
        assert!(xeon_prod.use_int8_inference);

        let xeon_vk_ci = RuntimeProfile::auto_select_with_options(&xeon_lavapipe, true);
        assert!(
            matches!(xeon_vk_ci.backend, ComputeBackend::NcnnVulkan { device_index: 0 }),
            "VOXFLOW_TEST_SOFTWARE_VULKAN=1 override must select software Vulkan device 0, got {:?}",
            xeon_vk_ci.backend
        );
    }

    #[test]
    fn all_seven_hardware_tiers_classify_and_a16_erratum_enforced() {
        let mut s1 = sample_base_caps();
        s1.os = PlatformOs::MacOs;
        s1.arch = CpuArch::Aarch64;
        s1.apple_ane = classify_apple_silicon_chip("Apple M3 Pro", true);
        let p_s1 = RuntimeProfile::auto_select_with_options(&s1, false);
        assert_eq!(p_s1.tier, HardwareTier::S1AppleMacAne);
        assert_eq!(p_s1.backend, ComputeBackend::CoreMlAne);
        assert!(p_s1.use_int8_inference);

        let mut s2_a16 = sample_base_caps();
        s2_a16.os = PlatformOs::Ios;
        s2_a16.arch = CpuArch::Aarch64;
        s2_a16.total_ram_mb = 6_144;
        s2_a16.apple_ane = classify_apple_silicon_chip("Apple A16 Bionic", false);
        let p_s2_a16 = RuntimeProfile::auto_select_with_options(&s2_a16, false);
        assert_eq!(p_s2_a16.tier, HardwareTier::S2AppleIosAne);
        assert!(
            !p_s2_a16.use_int8_inference,
            "A16 must disable linear INT8 ASR weights per FluidAudio #828"
        );
        assert_eq!(p_s2_a16.final_model_id, "sense-voice-small-coreml-fp16");

        let mut tier_a = sample_base_caps();
        tier_a.vulkan_devices.push(VulkanGpuCaps {
            device_index: 0,
            device_name: "NVIDIA GeForce RTX 4070".to_owned(),
            vendor_id: 0x10de,
            device_type: VulkanDeviceType::Discrete,
            rough_score: 92,
            vram_mb: 12_288,
            fp16_packed: true,
            fp16_storage: true,
            fp16_arithmetic: true,
            int8_packed: true,
            int8_storage: true,
            int8_arithmetic: true,
            bf16_packed: true,
            cooperative_matrix: true,
        });
        let p_a = RuntimeProfile::auto_select_with_options(&tier_a, false);
        assert_eq!(p_a.tier, HardwareTier::ADiscreteVulkan);
        assert_eq!(p_a.backend, ComputeBackend::NcnnVulkan { device_index: 0 });
        assert!(p_a.use_cooperative_matrix);

        let mut tier_b = sample_base_caps();
        tier_b.physical_big_cores = 8;
        tier_b.vulkan_devices.push(VulkanGpuCaps {
            device_index: 0,
            device_name: "AMD Radeon 780M".to_owned(),
            vendor_id: 0x1002,
            device_type: VulkanDeviceType::Integrated,
            rough_score: 38,
            vram_mb: 4_096,
            fp16_packed: true,
            fp16_storage: true,
            fp16_arithmetic: true,
            int8_packed: true,
            int8_storage: true,
            int8_arithmetic: false,
            bf16_packed: false,
            cooperative_matrix: false,
        });
        let p_b = RuntimeProfile::auto_select_with_options(&tier_b, false);
        assert_eq!(p_b.tier, HardwareTier::BHybridIntegratedVulkan);
        assert_eq!(
            p_b.backend,
            ComputeBackend::NcnnHybridVulkanCpu { device_index: 0 }
        );
        assert_eq!(p_b.streaming_threads, 6);

        let p_d = RuntimeProfile::auto_select_with_options(&sample_base_caps(), false);
        assert_eq!(p_d.tier, HardwareTier::DMainstreamSimdCpu);
        assert!(!p_d.enable_tier3_slm);

        let mut tier_e = sample_base_caps();
        tier_e.physical_big_cores = 2;
        let p_e = RuntimeProfile::auto_select_with_options(&tier_e, false);
        assert_eq!(p_e.tier, HardwareTier::ELowResourceCpu);
        assert!(!p_e.enable_tier2_tagger);
        assert!(p_e.streaming_model_id.is_empty());
        assert_eq!(p_e.final_model_id, "sense-voice-int8");
    }

    #[test]
    fn auto_discovers_workspace_models_directory_and_resolves_bundles() {
        let (_, profile) = auto_profile().expect("auto_profile must succeed");
        let bundles =
            ModelBundlePaths::auto_discover(&profile).expect("must discover workspace models/");
        assert!(bundles.silero_vad_param.is_file());
        assert!(bundles.silero_vad_bin.is_file());
        assert!(bundles.sense_voice_param.is_file());
        assert!(bundles.sense_voice_bin.is_file());
        assert!(bundles.sense_voice_tokens.is_file());
    }

    #[test]
    fn discovers_standalone_exe_dir_windows_localappdata_linux_xdg_and_macos_app_support() {
        use std::fs;
        use std::process;

        let sandbox = env::temp_dir().join(format!("vf-hw-discover-{}", process::id()));
        let _ = fs::remove_dir_all(&sandbox);

        let touch_valid_models = |models_dir: &Path| {
            let vad_dir = models_dir.join("silero-vad");
            fs::create_dir_all(&vad_dir).expect("create vad dir");
            fs::write(vad_dir.join("silero.ncnn.param"), "7767517\n1 1\n").expect("write param");
        };

        let manifest_only_cwd = sandbox.join("fresh-git-clone");
        fs::create_dir_all(manifest_only_cwd.join("models")).expect("create manifest-only models");
        fs::write(manifest_only_cwd.join("models/MANIFEST.json"), "{}").expect("write manifest");

        let standalone_dir = sandbox.join("unpacked-release");
        let standalone_exe = standalone_dir.join("voxflow-windows.exe");
        let standalone_models = standalone_dir.join("models");
        touch_valid_models(&standalone_models);

        let resolved_exe_models = discover_models_dir_from(ModelDiscoveryInputs {
            current_dir: Some(&manifest_only_cwd),
            current_exe: Some(&standalone_exe),
            ..ModelDiscoveryInputs::default()
        })
        .expect("must skip manifest-only cwd and discover <exe_dir>/models");
        assert_eq!(resolved_exe_models, standalone_models);

        let win_local_app_data = sandbox.join("WinLocalAppData");
        let win_models = win_local_app_data.join("VoxFlow").join("models");
        touch_valid_models(&win_models);
        let resolved_win = discover_models_dir_from(ModelDiscoveryInputs {
            current_dir: Some(&manifest_only_cwd),
            current_exe: Some(&sandbox.join("elsewhere/voxflow-windows.exe")),
            local_app_data: Some(&win_local_app_data),
            ..ModelDiscoveryInputs::default()
        })
        .expect("must discover %LOCALAPPDATA%\\VoxFlow\\models");
        assert_eq!(resolved_win, win_models);

        let xdg_root = sandbox.join("xdg-data");
        let xdg_models = xdg_root.join("voxflow").join("models");
        touch_valid_models(&xdg_models);
        let resolved_xdg = discover_models_dir_from(ModelDiscoveryInputs {
            xdg_data_home: Some(&xdg_root),
            ..ModelDiscoveryInputs::default()
        })
        .expect("must discover $XDG_DATA_HOME/voxflow/models");
        assert_eq!(resolved_xdg, xdg_models);

        let mac_home = sandbox.join("mac-home");
        let mac_models = mac_home
            .join("Library")
            .join("Application Support")
            .join("VoxFlow")
            .join("models");
        touch_valid_models(&mac_models);
        let resolved_mac = discover_models_dir_from(ModelDiscoveryInputs {
            home_dir: Some(&mac_home),
            ..ModelDiscoveryInputs::default()
        })
        .expect("must discover ~/Library/Application Support/VoxFlow/models");
        assert_eq!(resolved_mac, mac_models);

        let mac_sys = sandbox.join("mac-system-support");
        let mac_sys_models = mac_sys.join("VoxFlow").join("models");
        touch_valid_models(&mac_sys_models);
        let resolved_mac_sys = discover_models_dir_from(ModelDiscoveryInputs {
            system_app_support: Some(&mac_sys),
            ..ModelDiscoveryInputs::default()
        })
        .expect("must discover /Library/Application Support/VoxFlow/models");
        assert_eq!(resolved_mac_sys, mac_sys_models);

        let _ = fs::remove_dir_all(&sandbox);
    }
}
