import CoreML
import Darwin
import Foundation

/// Detected Apple Silicon or Intel processor family for CoreML compute-unit and quantization routing.
public enum SiliconChipGeneration: String, Sendable, Equatable, Codable {
    case m1 = "M1"
    case m2 = "M2"
    case m3 = "M3"
    case m4 = "M4"
    case m5 = "M5"
    case a15 = "A15"
    case a16 = "A16"
    case a17 = "A17"
    case a18 = "A18"
    case a19 = "A19"
    case appleSiliconFuture = "AppleSilicon"
    case intelX86_64 = "x86_64"

    /// True when running on Apple Silicon equipped with the 16-core Apple Neural Engine.
    public var hasNeuralEngine: Bool {
        self != .intelX86_64
    }
}

/// Zero-config hardware tier classification matching `04-hardware-ncnn-ane-architecture.md` §4.1.
public enum ANEHardwareTier: String, Sendable, Equatable, Codable {
    case s1AppleSiliconMac = "S1"
    case s2AppleSiliconMobile = "S2"
    case intelFallback = "IntelFallback"
}

/// ASR Conformer/SANM encoder quantization variant guarding against A16 linear INT8 failure.
public enum ASREncoderQuantizationMode: String, Sendable, Equatable, Codable {
    case int8OrSparsePalette = "int8_sparse_palette"
    case lut6OrFP16SafeForA16 = "lut6_grouped_fp16_safe"
}

/// SLM decoder weight compression policy keeping embedding and LM head in LUT8/FP16.
public enum SLMQuantizationMode: String, Sendable, Equatable, Codable {
    case lut6Grouped16 = "lut6_group16"
    case int4Block32 = "int4_block32"
}

/// Immutable hardware capability snapshot probed via `sysctlbyname` in `< 1 ms`.
public struct ANEHardwareProfile: Sendable, Equatable {
    public let chipGeneration: SiliconChipGeneration
    public let tier: ANEHardwareTier
    public let machineIdentifier: String
    public let cpuBrandString: String
    public let physicalPerformanceCores: Int
    public let logicalCores: Int
    public let totalMemoryBytes: UInt64

    public init(
        chipGeneration: SiliconChipGeneration,
        tier: ANEHardwareTier,
        machineIdentifier: String,
        cpuBrandString: String,
        physicalPerformanceCores: Int,
        logicalCores: Int,
        totalMemoryBytes: UInt64
    ) {
        self.chipGeneration = chipGeneration
        self.tier = tier
        self.machineIdentifier = machineIdentifier
        self.cpuBrandString = cpuBrandString
        self.physicalPerformanceCores = max(1, physicalPerformanceCores)
        self.logicalCores = max(1, logicalCores)
        self.totalMemoryBytes = totalMemoryBytes
    }

    /// Rule 1: Forces `.cpuAndNeuralEngine` on Apple Silicon to prevent Metal GPU wake and 2-6 ms sync stalls.
    public var mlComputeUnits: MLComputeUnits {
        switch chipGeneration {
        case .intelX86_64:
            return .all
        default:
            return .cpuAndNeuralEngine
        }
    }

    /// FluidAudio #828: Linear INT8 Conformer encoders fail `MLModel.load` (-14) on Apple A16 across all compute units.
    public var requiresA16FP16EncoderGuard: Bool {
        if chipGeneration == .a16 {
            return true
        }
        switch machineIdentifier {
        case "iPhone15,2", "iPhone15,3", "iPhone16,1", "iPhone16,2":
            return true
        default:
            return false
        }
    }

    /// Selects the hardware-safe ASR encoder weight bundle variant without user configuration.
    public var asrEncoderQuantization: ASREncoderQuantizationMode {
        requiresA16FP16EncoderGuard ? .lut6OrFP16SafeForA16 : .int8OrSparsePalette
    }

    /// Selects grouped LUT6 on 8 GB Macs and LUT6 / blockwise INT4 on >= 8 GB Apple Silicon.
    public var slmQuantization: SLMQuantizationMode {
        totalMemoryBytes >= (16 * 1024 * 1024 * 1024) ? .lut6Grouped16 : .int4Block32
    }

    /// Enables Tier-3 speculative ANE SLM rewriting automatically on Apple Silicon Macs with >= 8 GB RAM.
    public var supportsTier3SpeculativeSLM: Bool {
        chipGeneration.hasNeuralEngine && totalMemoryBytes >= (8 * 1024 * 1024 * 1024)
    }

    /// Probes the current macOS host via `sysctlbyname`.
    public static func probeCurrentHost() -> ANEHardwareProfile {
        let isArm64 = (sysctlInt("hw.optional.arm64") ?? 0) == 1
        let brand = sysctlString("machdep.cpu.brand_string") ?? (isArm64 ? "Apple Silicon" : "Intel x86_64")
        let machine = sysctlString("hw.machine") ?? (isArm64 ? "arm64" : "x86_64")
        let modelId = sysctlString("hw.model") ?? machine
        let pCores = sysctlInt("hw.perflevel0.physicalcpu")
            ?? sysctlInt("hw.physicalcpu")
            ?? ProcessInfo.processInfo.activeProcessorCount
        let logical = sysctlInt("hw.logicalcpu") ?? ProcessInfo.processInfo.activeProcessorCount
        let memBytes = sysctlUInt64("hw.memsize") ?? ProcessInfo.processInfo.physicalMemory

        let chip = classifyChip(isArm64: isArm64, brand: brand, modelIdentifier: modelId)
        let tier: ANEHardwareTier = chip.hasNeuralEngine ? .s1AppleSiliconMac : .intelFallback

        return ANEHardwareProfile(
            chipGeneration: chip,
            tier: tier,
            machineIdentifier: modelId,
            cpuBrandString: brand,
            physicalPerformanceCores: pCores,
            logicalCores: logical,
            totalMemoryBytes: memBytes
        )
    }

    /// Classifies an Apple Silicon or Intel processor signature for unit tests and runtime probing.
    public static func classifyChip(
        isArm64: Bool,
        brand: String,
        modelIdentifier: String
    ) -> SiliconChipGeneration {
        if !isArm64 && !brand.localizedCaseInsensitiveContains("Apple") {
            return .intelX86_64
        }
        let upperBrand = brand.uppercased()
        let trimmedModel = modelIdentifier.trimmingCharacters(in: .whitespacesAndNewlines)

        if trimmedModel == "iPhone15,2" || trimmedModel == "iPhone15,3"
            || trimmedModel == "iPhone16,1" || trimmedModel == "iPhone16,2"
            || upperBrand.contains("A16")
        {
            return .a16
        }
        if upperBrand.contains("M5") { return .m5 }
        if upperBrand.contains("M4") { return .m4 }
        if upperBrand.contains("M3") { return .m3 }
        if upperBrand.contains("M2") { return .m2 }
        if upperBrand.contains("M1") { return .m1 }
        if upperBrand.contains("A19") { return .a19 }
        if upperBrand.contains("A18") { return .a18 }
        if upperBrand.contains("A17") { return .a17 }
        if upperBrand.contains("A15") { return .a15 }
        return isArm64 ? .appleSiliconFuture : .intelX86_64
    }

    /// Produces a configured `MLModelConfiguration` pinned to the Rule 1 compute unit policy.
    public func makeModelConfiguration() -> MLModelConfiguration {
        let config = MLModelConfiguration()
        config.computeUnits = mlComputeUnits
        config.allowLowPrecisionAccumulationOnGPU = true
        return config
    }

    private static func sysctlString(_ name: String) -> String? {
        var size: Int = 0
        guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else {
            return nil
        }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else {
            return nil
        }
        let bytes = buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
        return String(decoding: bytes, as: UTF8.self)
    }

    private static func sysctlInt(_ name: String) -> Int? {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else {
            return nil
        }
        return Int(value)
    }

    private static func sysctlUInt64(_ name: String) -> UInt64? {
        var value: UInt64 = 0
        var size = MemoryLayout<UInt64>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0 else {
            return nil
        }
        return value
    }
}
