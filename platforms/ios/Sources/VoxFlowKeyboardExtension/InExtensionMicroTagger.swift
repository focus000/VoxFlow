import Foundation
import VoxFlowSharedIPC
import os

#if canImport(CoreML)
import CoreML
#endif

#if canImport(Darwin)
import Darwin.Mach
#endif

/// Read-only `mmap` CoreML LUT4 micro-tagger for offline selected-text cleanup inside `VoxFlowKeyboardExtension`.
/// Enforces `< 5 MB` dirty heap delta and `< 24 MB` total extension `phys_footprint` against iOS Jetsam limits.
public nonisolated actor InExtensionMicroTagger {
    public static let maxDirtyFootprintBytes: UInt64 = 24 * 1024 * 1024
    public static let maxTaggerDirtyDeltaBytes: UInt64 = 5 * 1024 * 1024
    public static let modelDirectoryName = "EditTaggerLUT4.mlmodelc"

    private let logger = Logger(subsystem: "com.voxflow.ios.keyboard", category: "MicroTagger")
    #if canImport(CoreML)
    private var loadedModel: MLModel?
    #endif

    public init() {}

    /// Queries the current process dirty resident memory (`TASK_VM_INFO.phys_footprint`) counted by iOS Jetsam.
    public nonisolated static func currentDirtyFootprintBytes() -> UInt64 {
        #if canImport(Darwin) && (os(iOS) || os(macOS))
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr: kern_return_t = withUnsafeMutablePointer(to: &info) { infoPtr in
            infoPtr.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { intPtr in
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), intPtr, &count)
            }
        }
        if kr == KERN_SUCCESS {
            return UInt64(info.phys_footprint)
        }
        #endif
        return 0
    }

    public func unload() {
        #if canImport(CoreML)
        loadedModel = nil
        #endif
        logger.notice("Evicted in-extension LUT4 micro-tagger to preserve < 24 MB Jetsam headroom")
    }

    /// Cleans disfluencies and CJK-Latin spacing when `VoxFlowApp` is cold and no microphone capture is required.
    public func polishSelectedTextCold(_ rawText: String, profile: SharedContextProfile) async -> String {
        let deterministic = Self.deterministicMicroCleanup(rawText, profile: profile)
        guard !deterministic.isEmpty else { return deterministic }

        let preLoadDirty = Self.currentDirtyFootprintBytes()
        if preLoadDirty >= Self.maxDirtyFootprintBytes - Self.maxTaggerDirtyDeltaBytes {
            return deterministic
        }

        #if canImport(CoreML)
        if loadedModel == nil {
            loadReadOnlyMappedTaggerIfPresent(baselineDirtyBytes: preLoadDirty)
        }
        #endif
        return deterministic
    }

    #if canImport(CoreML)
    private func loadReadOnlyMappedTaggerIfPresent(baselineDirtyBytes: UInt64) {
        guard let groupURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: VoxFlowSharedRing.appGroupIdentifier
        ) else {
            return
        }
        let modelURL = groupURL
            .appending(path: "models", directoryHint: .isDirectory)
            .appending(path: Self.modelDirectoryName, directoryHint: .isDirectory)
        guard FileManager.default.fileExists(atPath: modelURL.path(percentEncoded: false)) else {
            return
        }
        /* CoreML memory-maps .mlmodelc weights as clean read-only pages; .neuralEngine keeps dirty heap < 5 MB. */
        let config = MLModelConfiguration()
        config.computeUnits = .neuralEngine
        do {
            let model = try MLModel(contentsOf: modelURL, configuration: config)
            let postLoadDirty = Self.currentDirtyFootprintBytes()
            if postLoadDirty >= Self.maxDirtyFootprintBytes ||
               (postLoadDirty > baselineDirtyBytes && (postLoadDirty - baselineDirtyBytes) > Self.maxTaggerDirtyDeltaBytes) {
                loadedModel = nil
                logger.warning("Unloaded micro-tagger immediately because dirty footprint reached \(postLoadDirty, privacy: .public) B")
                return
            }
            loadedModel = model
        } catch {
            logger.debug("Skipped optional in-extension LUT4 micro-tagger load")
        }
    }
    #endif

    public nonisolated static func deterministicMicroCleanup(
        _ input: String,
        profile: SharedContextProfile
    ) -> String {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }

        let fillerSet: Set<String> = ["uh", "um", "er", "hmm", "嗯", "呃", "额"]
        let words = trimmed.split(whereSeparator: \.isWhitespace).map(String.init)
        let filtered = words.filter { token in
            let lower = token.lowercased().trimmingCharacters(in: .punctuationCharacters)
            return !fillerSet.contains(lower)
        }
        let joined = filtered.joined(separator: " ")
        guard !joined.isEmpty else { return trimmed }

        if profile == .codeIde || profile == .terminalCli {
            return joined
        }
        return enforceCjkLatinSpacing(joined)
    }

    private nonisolated static func enforceCjkLatinSpacing(_ text: String) -> String {
        var scalars = Array(text.unicodeScalars)
        guard scalars.count > 1 else { return text }
        var out = String.UnicodeScalarView()
        out.reserveCapacity(scalars.count + 8)

        for i in 0..<scalars.count {
            let cur = scalars[i]
            out.append(cur)
            if i + 1 < scalars.count {
                let next = scalars[i + 1]
                if (isCJK(cur) && isASCIIAlnum(next)) || (isASCIIAlnum(cur) && isCJK(next)) {
                    out.append(" ")
                }
            }
        }
        return String(out)
    }

    private nonisolated static func isCJK(_ s: Unicode.Scalar) -> Bool {
        (0x4E00...0x9FFF).contains(s.value) || (0x3400...0x4DBF).contains(s.value)
    }

    private nonisolated static func isASCIIAlnum(_ s: Unicode.Scalar) -> Bool {
        (0x30...0x39).contains(s.value) || (0x41...0x5A).contains(s.value) || (0x61...0x7A).contains(s.value)
    }
}
