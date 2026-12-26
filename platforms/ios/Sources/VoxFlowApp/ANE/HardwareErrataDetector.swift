import Foundation
import VoxFlowSharedIPC

#if canImport(Darwin)
import Darwin
#endif

/// CoreML ANE encoder quantization tier selected silently by `HardwareErrataDetector`.
public nonisolated enum EncoderQuantizationTier: String, Sendable, Equatable {
    case fp16OrPalettizedLUT6 = "fp16-lut6"
    case int8OrSparsePalette = "int8-sparse-palette"
}

/// CoreML ANE post-ASR FastPolish tier selected silently by physical RAM and chip generation.
public nonisolated enum LocalPolishTierPolicy: String, Sendable, Equatable {
    case tier1And2EditTagger = "tier1-2-tagger-29mb"
    case tier1To3MultifunctionSLM = "tier1-2-3-slm-mlstate"
}

/// Immutable Apple Silicon iOS hardware profile (`Tier S2`) with `FluidAudio #828` A16 INT8 erratum guard.
public nonisolated struct IOSHardwareProfile: Sendable, Equatable {
    /// Apple A16 Bionic model identifiers affected by CoreML linear INT8 Conformer plan error `-14` (`FluidAudio #828`).
    public static let a16ErratumModelIdentifiers: Set<String> = [
        "iPhone15,2",
        "iPhone15,3",
        "iPhone16,1",
        "iPhone16,2"
    ]

    public static let sixGigabytesBytes: UInt64 = 6 * 1024 * 1024 * 1024

    public let machineIdentifier: String
    public let physicalMemoryBytes: UInt64
    public let activeProcessorCount: Int
    public let requiresA16Fp16EncoderFallback: Bool
    public let encoderQuantization: EncoderQuantizationTier
    public let polishPolicy: LocalPolishTierPolicy

    public init(
        machineIdentifier: String,
        physicalMemoryBytes: UInt64,
        activeProcessorCount: Int
    ) {
        self.machineIdentifier = machineIdentifier
        self.physicalMemoryBytes = physicalMemoryBytes
        self.activeProcessorCount = max(activeProcessorCount, 1)

        /* Verified Hardware Erratum (FluidAudio #828): Linear INT8 Conformer encoders fail MLModel.load on A16 with error -14. */
        let isA16 = Self.a16ErratumModelIdentifiers.contains(machineIdentifier)
        self.requiresA16Fp16EncoderFallback = isA16
        self.encoderQuantization = isA16 ? .fp16OrPalettizedLUT6 : .int8OrSparsePalette
        self.polishPolicy = physicalMemoryBytes >= Self.sixGigabytesBytes
            ? .tier1To3MultifunctionSLM
            : .tier1And2EditTagger
    }

    public var streamingEncoderModelName: String {
        switch encoderQuantization {
        case .fp16OrPalettizedLUT6:
            "ParakeetEOU120M-FP16-LUT6.mlmodelc"
        case .int8OrSparsePalette:
            "ParakeetEOU120M-INT8.mlmodelc"
        }
    }

    public var finalEncoderModelName: String {
        switch encoderQuantization {
        case .fp16OrPalettizedLUT6:
            "SenseVoiceSmall-FP16-LUT6.mlmodelc"
        case .int8OrSparsePalette:
            "SenseVoiceSmall-INT8-Palette.mlmodelc"
        }
    }

    public var editTaggerModelName: String {
        "FastPolishEditTagger-BC1S-LUT6.mlmodelc"
    }

    public var slmRewriterModelName: String? {
        switch polishPolicy {
        case .tier1And2EditTagger:
            nil
        case .tier1To3MultifunctionSLM:
            "SmolLM2-360M-ANEMLL-INT4-LUT6.mlmodelc"
        }
    }
}

/// Zero-config hardware capability probe for iOS 18+ Apple Neural Engine execution.
public nonisolated enum HardwareErrataDetector {
    public static func probeCurrentDevice() -> IOSHardwareProfile {
        let machine = queryMachineIdentifier()
        let ram = ProcessInfo.processInfo.physicalMemory
        let cores = ProcessInfo.processInfo.activeProcessorCount
        return IOSHardwareProfile(
            machineIdentifier: machine,
            physicalMemoryBytes: ram,
            activeProcessorCount: cores
        )
    }

    public static func probe(
        machineIdentifier: String,
        physicalMemoryBytes: UInt64,
        activeProcessorCount: Int = 6
    ) -> IOSHardwareProfile {
        IOSHardwareProfile(
            machineIdentifier: machineIdentifier,
            physicalMemoryBytes: physicalMemoryBytes,
            activeProcessorCount: activeProcessorCount
        )
    }

    public static func queryMachineIdentifier() -> String {
        if let simModel = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"],
           !simModel.isEmpty {
            return simModel
        }
        #if canImport(Darwin)
        var size: Int = 0
        if sysctlbyname("hw.machine", nil, &size, nil, 0) == 0, size > 1 {
            var buffer = Array(repeating: CChar(0), count: size)
            if sysctlbyname("hw.machine", &buffer, &size, nil, 0) == 0 {
                let end = buffer.firstIndex(of: 0) ?? buffer.count
                let bytes = buffer[0..<end].map { UInt8(bitPattern: $0) }
                let decoded = String(decoding: bytes, as: UTF8.self)
                if !decoded.isEmpty {
                    return decoded
                }
            }
        }
        #endif
        return "iPhone17,1"
    }
}
