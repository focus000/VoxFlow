use serde::{Deserialize, Serialize};

/// Target operating system family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlatformOs {
    Linux,
    Windows,
    MacOs,
    Ios,
}

/// Target CPU instruction set family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CpuArch {
    X86_64,
    Aarch64,
    Other,
}

/// Runtime-probed CPU vector instruction extensions used by `ncnn` ISA dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SimdFeatures {
    pub sse4_2: bool,
    pub avx2: bool,
    pub fma: bool,
    pub f16c: bool,
    pub avx_vnni: bool,
    pub avx512f: bool,
    pub avx512_vnni: bool,
    pub avx512_bf16: bool,
    pub avx512_fp16: bool,
    pub neon: bool,
    pub neon_fp16: bool,
    pub neon_dotprod: bool,
    pub neon_bf16: bool,
    pub neon_i8mm: bool,
    pub sve2: bool,
}

impl SimdFeatures {
    /// True when high-throughput INT8/FP16 dot-product instructions (`AVX-512 VNNI`,
    /// `AVX-512 FP16`, or ARMv8.6 `I8MM`) are available on CPU.
    pub const fn has_high_throughput_int8_or_fp16(&self) -> bool {
        self.avx512_vnni || self.avx512_fp16 || self.neon_i8mm
    }

    /// True when mainstream SIMD (`AVX2 + FMA` or ARM `DotProd`) is available.
    pub const fn has_mainstream_simd(&self) -> bool {
        (self.avx2 && self.fma) || self.neon_dotprod
    }
}

/// Vulkan physical device classification matching `VkPhysicalDeviceType` / `ncnn::GpuInfo::type()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VulkanDeviceType {
    Discrete = 0,
    Integrated = 1,
    Virtual = 2,
    CpuSoftware = 3,
    Other = 4,
}

impl VulkanDeviceType {
    pub const fn from_ncnn_type(raw: i32) -> Self {
        match raw {
            0 => Self::Discrete,
            1 => Self::Integrated,
            2 => Self::Virtual,
            3 => Self::CpuSoftware,
            _ => Self::Other,
        }
    }

    /// Mesa `llvmpipe` / `lavapipe` reports `VK_PHYSICAL_DEVICE_TYPE_CPU` (`3`) on headless Linux VMs
    /// and runs 3-6x slower than native `ncnn` AVX-512/AVX2 kernels. Only real discrete or integrated
    /// GPUs qualify unless `allow_software_for_test` (`VOXFLOW_TEST_SOFTWARE_VULKAN=1`) is enabled.
    pub const fn is_usable_accelerator(self, allow_software_for_test: bool) -> bool {
        match self {
            Self::Discrete | Self::Integrated => true,
            Self::CpuSoftware => allow_software_for_test,
            Self::Virtual | Self::Other => false,
        }
    }
}

/// Capability snapshot for a single Vulkan compute device probed via `ncnn::get_gpu_info()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VulkanGpuCaps {
    pub device_index: i32,
    pub device_name: String,
    pub vendor_id: u32,
    pub device_type: VulkanDeviceType,
    pub rough_score: u32,
    pub vram_mb: u64,
    pub fp16_packed: bool,
    pub fp16_storage: bool,
    pub fp16_arithmetic: bool,
    pub int8_packed: bool,
    pub int8_storage: bool,
    pub int8_arithmetic: bool,
    pub bf16_packed: bool,
    pub cooperative_matrix: bool,
}

/// Apple Silicon Neural Engine capability descriptor for macOS (`M1..M5`) and iOS (`A14..A19`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppleAneCaps {
    pub chip_name: String,
    pub ane_cores: u32,
    pub estimated_tops: u32,
    /// Apple A16 CoreML planner rejects linear INT8 Conformer encoders with error `-14`
    /// (`FluidAudio #828`), requiring FP16 or LUT6 palettized weights on A16 devices.
    pub requires_a16_fp16_asr_workaround: bool,
    /// True on macOS 15+ / iOS 18+ where CoreML `MLState` supports zero-copy in-place KV caches.
    pub supports_mlstate_kv_cache: bool,
}

/// Complete silent hardware audit produced in `< 8 ms` by `voxflow-hw`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareCapabilities {
    pub os: PlatformOs,
    pub arch: CpuArch,
    pub cpu_brand: String,
    pub physical_big_cores: u32,
    pub logical_cores: u32,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub simd: SimdFeatures,
    pub vulkan_devices: Vec<VulkanGpuCaps>,
    pub apple_ane: Option<AppleAneCaps>,
}

/// Zero-config hardware capability tier selected silently without user model pickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HardwareTier {
    S1AppleMacAne,
    S2AppleIosAne,
    ADiscreteVulkan,
    BHybridIntegratedVulkan,
    CHighSimdCpu,
    DMainstreamSimdCpu,
    ELowResourceCpu,
}

impl HardwareTier {
    pub const fn allows_tier2_tagger(self) -> bool {
        !matches!(self, Self::ELowResourceCpu)
    }

    pub const fn allows_tier3_slm(self) -> bool {
        matches!(
            self,
            Self::S1AppleMacAne
                | Self::S2AppleIosAne
                | Self::ADiscreteVulkan
                | Self::BHybridIntegratedVulkan
                | Self::CHighSimdCpu
        )
    }
}

/// Selected neural execution backend derived from [`HardwareCapabilities`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ComputeBackend {
    CoreMlAne,
    NcnnVulkan { device_index: i32 },
    NcnnHybridVulkanCpu { device_index: i32 },
    NcnnCpuSimd,
}

/// Resolved zero-config execution policy consumed by `voxflow-asr` and `voxflow-polish`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeProfile {
    pub tier: HardwareTier,
    pub backend: ComputeBackend,
    pub streaming_threads: u32,
    pub batch_threads: u32,
    pub use_fp16_packed: bool,
    pub use_fp16_storage: bool,
    pub use_fp16_arithmetic: bool,
    pub use_int8_inference: bool,
    pub use_cooperative_matrix: bool,
    pub use_mapped_model_loading: bool,
    pub enable_tier2_tagger: bool,
    pub enable_tier3_slm: bool,
    pub streaming_model_id: String,
    pub final_model_id: String,
    pub slm_model_id: Option<String>,
}
