use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use voxflow_hw::{
    ComputeBackend, HardwareCapabilities, HardwareCapabilitiesExt, HardwareTier, ModelBundlePaths,
    RuntimeProfile, RuntimeProfileExt, VulkanDeviceType,
};
use voxflow_types::{VoxError, VoxResult};

use crate::stats::{sha256_file, HostMicroarchAudit, LatencyStats};

/// Audited model artifact file record with verified byte length and SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFileAudit {
    pub role: String,
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

/// Proof record showing software Vulkan ICD (`llvmpipe` / `lavapipe`) detection and production rejection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LavapipeTrapProof {
    pub software_vulkan_detected: bool,
    pub software_device_names: Vec<String>,
    pub production_rejected_software_vulkan: bool,
    pub production_selected_tier: HardwareTier,
    pub production_selected_backend: ComputeBackend,
    pub ci_override_selected_backend: ComputeBackend,
}

/// Structured output of the `hw-probe` subcommand.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HwProbeReport {
    pub probe_latency: LatencyStats,
    pub capabilities: HardwareCapabilities,
    pub microarch: HostMicroarchAudit,
    pub production_profile: RuntimeProfile,
    pub lavapipe_trap_proof: LavapipeTrapProof,
    pub models_root: String,
    pub total_model_bytes: u64,
    pub model_files: Vec<ModelFileAudit>,
}

/// Executes the `hw-probe` audit across `probe_trials` hardware probes and verifies all discovered model weights.
pub fn run_hw_probe(probe_trials: usize) -> VoxResult<HwProbeReport> {
    let trials = probe_trials.max(5);
    let _warmup = HardwareCapabilities::probe()?;

    let mut nanos = Vec::with_capacity(trials);
    let mut latest_caps = None;
    for _ in 0..trials {
        let t0 = Instant::now();
        let caps = HardwareCapabilities::probe()?;
        nanos.push(t0.elapsed().as_nanos());
        latest_caps = Some(caps);
    }

    let capabilities = latest_caps.ok_or_else(|| VoxError::HardwareProbe {
        detail: "hardware probe produced zero samples".to_owned(),
    })?;
    let microarch = HostMicroarchAudit::probe();
    let production_profile = RuntimeProfile::auto_select_with_options(&capabilities, false);
    let ci_override_profile = RuntimeProfile::auto_select_with_options(&capabilities, true);

    let software_device_names: Vec<String> = capabilities
        .vulkan_devices
        .iter()
        .filter(|g| g.device_type == VulkanDeviceType::CpuSoftware)
        .map(|g| g.device_name.clone())
        .collect();
    let software_vulkan_detected = !software_device_names.is_empty();
    let production_uses_software_vk = match production_profile.backend {
        ComputeBackend::NcnnVulkan { device_index }
        | ComputeBackend::NcnnHybridVulkanCpu { device_index } => capabilities
            .vulkan_devices
            .iter()
            .any(|g| {
                g.device_index == device_index && g.device_type == VulkanDeviceType::CpuSoftware
            }),
        ComputeBackend::NcnnCpuSimd | ComputeBackend::CoreMlAne => false,
    };

    let lavapipe_trap_proof = LavapipeTrapProof {
        software_vulkan_detected,
        software_device_names,
        production_rejected_software_vulkan: !production_uses_software_vk,
        production_selected_tier: production_profile.tier,
        production_selected_backend: production_profile.backend,
        ci_override_selected_backend: ci_override_profile.backend,
    };

    let bundle = ModelBundlePaths::auto_discover(&production_profile)?;
    let mut audited_specs: Vec<(&str, PathBuf)> = vec![
        ("silero_vad.param", bundle.silero_vad_param.clone()),
        ("silero_vad.bin", bundle.silero_vad_bin.clone()),
        ("sense_voice_int8.param", bundle.sense_voice_param.clone()),
        ("sense_voice_int8.bin", bundle.sense_voice_bin.clone()),
        ("sense_voice_tokens.txt", bundle.sense_voice_tokens.clone()),
    ];
    if bundle.has_streaming_zipformer() {
        audited_specs.extend([
            ("zipformer_encoder.param", bundle.zipformer_encoder_param.clone()),
            ("zipformer_encoder.bin", bundle.zipformer_encoder_bin.clone()),
            ("zipformer_decoder.param", bundle.zipformer_decoder_param.clone()),
            ("zipformer_decoder.bin", bundle.zipformer_decoder_bin.clone()),
            ("zipformer_joiner.param", bundle.zipformer_joiner_param.clone()),
            ("zipformer_joiner.bin", bundle.zipformer_joiner_bin.clone()),
            ("zipformer_tokens.txt", bundle.zipformer_tokens.clone()),
        ]);
    }
    if bundle.has_qwen3_slm() {
        audited_specs.push(("qwen3_model.json", bundle.qwen3_slm_dir.join("model.json")));
        audited_specs.push(("qwen3_decoder.param", bundle.qwen3_slm_dir.join("qwen3_decoder.ncnn.param")));
        audited_specs.push(("qwen3_decoder.bin", bundle.qwen3_slm_dir.join("qwen3_decoder.ncnn.bin")));
        audited_specs.push(("qwen3_embed_token.param", bundle.qwen3_slm_dir.join("qwen3_embed_token.ncnn.param")));
        audited_specs.push(("qwen3_embed_token.bin", bundle.qwen3_slm_dir.join("qwen3_embed_token.ncnn.bin")));
        audited_specs.push(("qwen3_proj_out.param", bundle.qwen3_slm_dir.join("qwen3_proj_out.ncnn.param")));
        audited_specs.push(("qwen3_vocab.txt", bundle.qwen3_slm_dir.join("vocab.txt")));
        audited_specs.push(("qwen3_merges.txt", bundle.qwen3_slm_dir.join("merges.txt")));
    }

    let mut model_files = Vec::with_capacity(audited_specs.len());
    let mut total_model_bytes = 0_u64;
    for (role, path) in &audited_specs {
        let (size_bytes, sha256) = sha256_file(path)?;
        total_model_bytes = total_model_bytes.saturating_add(size_bytes);
        model_files.push(ModelFileAudit {
            role: (*role).to_owned(),
            path: path.display().to_string(),
            size_bytes,
            sha256,
        });
    }

    Ok(HwProbeReport {
        probe_latency: LatencyStats::from_nanos(&nanos),
        capabilities,
        microarch,
        production_profile,
        lavapipe_trap_proof,
        models_root: bundle.models_root.display().to_string(),
        total_model_bytes,
        model_files,
    })
}
