import Accelerate
import CoreML
import Dispatch
import Foundation
import os

/// Active editor scene tags matching `VfContextProfileTag` in `include/voxflow.h`.
public enum ANEPolishProfile: UInt32, CaseIterable, Sendable, Equatable {
    case proseDocument = 0
    case codeIde = 1
    case terminalCli = 2
    case chatMessaging = 3
    case email = 4
    case selectedTextCommand = 5

    /// Static system-prompt prefix cached into a frozen `MLState` KV snapshot at startup.
    public var frozenSystemPrompt: String {
        switch self {
        case .proseDocument:
            return "Clean spoken disfluencies and self-corrections. Preserve exact spoken language and ZH/EN code-switching. Output clean prose."
        case .codeIde:
            return "Code IDE dictation. Preserve camelCase, snake_case, CLI flags, symbols, and spoken language verbatim. Do not capitalize after dots."
        case .terminalCli:
            return "Shell command dictation. Preserve flags, slashes, pipes, hyphens, and exact casing. Never add trailing periods."
        case .chatMessaging:
            return "Direct chat message. Strip fillers and repairs concisely while preserving casual tone and exact spoken ZH/EN words."
        case .email:
            return "Email composition. Strip disfluencies and self-corrections, preserve exact spoken language, and punctuate sentences clearly."
        case .selectedTextCommand:
            return "Transform <selected_text> strictly according to <instruction>. Output only the replacement text."
        }
    }
}

/// CoreML Apple Neural Engine inference runner enforcing all 7 ANE rules on a dedicated serial DMA queue.
public final class CoreMLANERunner: @unchecked Sendable {
    public let hardwareProfile: ANEHardwareProfile
    public let modelDirectory: URL

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "CoreMLANE")
    private let aneSerialQueue = DispatchQueue(
        label: "com.voxflow.ane.serial",
        qos: .userInteractive
    )

    private var memoryPressureSource: DispatchSourceMemoryPressure?
    private var vadModel: MLModel?
    private var streamingASRModels: [StreamingASRChunkBucket: MLModel] = [:]
    private var finalASRModels: [FinalASRWindowBucket: MLModel] = [:]
    private var editTaggerModels: [PolishTokenBucket: MLModel] = [:]
    private var polishSLMModels: [PolishTokenBucket: MLModel] = [:]

    @available(macOS 15.0, *)
    private final class StatefulANESnapshotStore {
        var streamingState: MLState?
        var frozenPromptStates: [ANEPolishProfile: MLState] = [:]
    }

    private let stateStoreBox: AnyObject?
    private var pingPongPools: [BC1SShape: IOSurfacePingPongBuffer] = [:]

    private var accumulatedSegmentPCM: [Float] = []
    private var pendingStreamingPCM: [Float] = []
    private var latestPartialText: String = ""
    private var adaptiveNoiseFloorDB: Float = -52.0
    private var evictedCountUnderPressure: UInt64 = 0

    public init(
        hardwareProfile: ANEHardwareProfile = .probeCurrentHost(),
        modelDirectory: URL? = nil
    ) {
        self.hardwareProfile = hardwareProfile
        if let explicitDir = modelDirectory {
            self.modelDirectory = explicitDir
        } else if let bundled = Bundle.main.resourceURL?.appendingPathComponent("CoreMLModels", isDirectory: true),
                  FileManager.default.fileExists(atPath: bundled.path)
        {
            self.modelDirectory = bundled
        } else {
            let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
                ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            self.modelDirectory = appSupport
                .appendingPathComponent("VoxFlow", isDirectory: true)
                .appendingPathComponent("CoreMLModels", isDirectory: true)
        }

        if #available(macOS 15.0, *) {
            self.stateStoreBox = StatefulANESnapshotStore()
        } else {
            self.stateStoreBox = nil
        }

        installMemoryPressureListener()
    }

    deinit {
        memoryPressureSource?.cancel()
    }

    /// Warms up CoreML ANE `.mlmodelc` bundles and frozen system-prompt `MLState` KV snapshots off the main actor.
    @concurrent
    public func warmupModels() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            aneSerialQueue.async { [weak self] in
                guard let self else {
                    continuation.resume()
                    return
                }
                self.loadModelsLocked()
                continuation.resume()
            }
        }
    }

    /// Synchronously forces clean-page CoreML and `IOSurface` eviction (invoked automatically under OS RAM pressure).
    public func evictCleanModelPagesForMemoryPressure() {
        aneSerialQueue.sync {
            releaseLoadedResourcesLocked(reason: "manual_or_test_pressure")
        }
    }

    /// Returns the number of times OS memory pressure triggered clean-page model release.
    public var memoryPressureEvictionCount: UInt64 {
        aneSerialQueue.sync { evictedCountUnderPressure }
    }

    /// Stage 0 Silero VAD callback (`VfVadProbFn`): evaluates a 32 ms (`512`-sample @ 16 kHz) frame in `< 0.1 ms`.
    public func evaluateVADProbability(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> Float {
        guard !pcm.isEmpty else { return 0.0 }
        return aneSerialQueue.sync {
            if vadModel == nil {
                tryLoadVADLocked()
            }
            if let model = vadModel,
               let prob = runCoreMLVADLocked(model: model, pcm: pcm)
            {
                return min(1.0, max(0.0, prob))
            }
            return computeSpectralEnergyVADLocked(pcm: pcm, sampleRateHz: sampleRateHz)
        }
    }

    /// Resets streaming Parakeet-EOU `MLState` and utterance PCM accumulator (`VfStreamResetFn`).
    public func resetStream() {
        aneSerialQueue.sync {
            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            pendingStreamingPCM.removeAll(keepingCapacity: true)
            latestPartialText = ""
            if #available(macOS 15.0, *), let store = stateStoreBox as? StatefulANESnapshotStore,
               let model = streamingASRModels[.ms160]
            {
                store.streamingState = model.makeState()
            }
        }
    }

    /// Path A Streaming ASR callback (`VfStreamPushPcmFn`): dispatches `{160ms, 320ms}` static bucket chunks on ANE.
    public func pushStreamingPCM(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> String {
        guard !pcm.isEmpty else { return "" }
        return aneSerialQueue.sync {
            let normalized = resampleTo16kHzIfNeeded(pcm: pcm, sampleRateHz: sampleRateHz)
            accumulatedSegmentPCM.append(contentsOf: normalized)
            pendingStreamingPCM.append(contentsOf: normalized)

            let minChunkSamples = StreamingASRChunkBucket.ms160.sampleCountAt16kHz
            guard pendingStreamingPCM.count >= minChunkSamples else {
                return latestPartialText
            }

            let bucket = StreamingASRChunkBucket.select(forSampleCount: pendingStreamingPCM.count)
            let consumeCount = min(pendingStreamingPCM.count, bucket.sampleCountAt16kHz)
            let chunkSlice = Array(pendingStreamingPCM.prefix(consumeCount))
            pendingStreamingPCM.removeFirst(consumeCount)

            if streamingASRModels[bucket] == nil {
                tryLoadStreamingBucketLocked(bucket)
            }
            if let model = streamingASRModels[bucket],
               let decoded = runCoreMLStreamingChunkLocked(model: model, bucket: bucket, samples: chunkSlice)
            {
                if !decoded.isEmpty {
                    latestPartialText = decoded
                }
            }
            return latestPartialText
        }
    }

    /// Path B Final Utterance ASR callback (`VfFinalTranscribeFn`): runs SenseVoiceSmall `{5s, 15s}` bucket on ANE.
    public func transcribeFinalUtterance() -> String {
        aneSerialQueue.sync {
            defer {
                pendingStreamingPCM.removeAll(keepingCapacity: true)
            }
            guard !accumulatedSegmentPCM.isEmpty else {
                return latestPartialText
            }

            let maxWindowSamples = FinalASRWindowBucket.seconds15.sampleCountAt16kHz
            var results: [String] = []
            var offset = 0

            while offset < accumulatedSegmentPCM.count {
                let end = min(offset + maxWindowSamples, accumulatedSegmentPCM.count)
                let slice = Array(accumulatedSegmentPCM[offset..<end])
                let bucket = FinalASRWindowBucket.select(forSampleCount: slice.count)
                if finalASRModels[bucket] == nil {
                    tryLoadFinalBucketLocked(bucket)
                }
                if let model = finalASRModels[bucket],
                   let piece = runCoreMLFinalWindowLocked(model: model, bucket: bucket, samples: slice),
                   !piece.isEmpty
                {
                    results.append(piece)
                }
                offset = end
            }

            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            let merged = results.joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
            let resolved = merged.isEmpty ? latestPartialText : merged
            logger.debug("Final ANE utterance completed (transcript=\(resolved, privacy: .private))")
            return resolved
        }
    }

    /// Stage 2 FastPolish ANE callback (`VfNeuralPolishFn`): runs BC1S Edit-Tagger or `MLState` + `PLD K=8` SLM.
    public func polishTranscript(
        rawText: String,
        profileTag: UInt32,
        selectedText: String,
        isSecureField: Bool
    ) -> String {
        let trimmedRaw = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRaw.isEmpty else { return "" }
        if isSecureField {
            return trimmedRaw
        }

        let profile = ANEPolishProfile(rawValue: profileTag) ?? .proseDocument
        return aneSerialQueue.sync {
            let deterministicCleaned = applyLanguagePreservingDeterministicPolish(
                rawText: trimmedRaw,
                profile: profile,
                selectedText: selectedText
            )

            let approxTokenCount = max(1, deterministicCleaned.utf8.count / 3)
            let bucket = PolishTokenBucket.select(forTokenCount: min(approxTokenCount, PolishTokenBucket.tokens256.rawValue))

            if profile == .selectedTextCommand,
               hardwareProfile.supportsTier3SpeculativeSLM
            {
                if polishSLMModels[bucket] == nil {
                    tryLoadPolishSLMBucketLocked(bucket)
                }
                if let slmModel = polishSLMModels[bucket],
                   let rewritten = runCoreMLSpeculativeSLMLocked(
                       model: slmModel,
                       bucket: bucket,
                       instruction: deterministicCleaned,
                       selectedText: selectedText,
                       profile: profile
                   ),
                   !rewritten.isEmpty
                {
                    logger.debug("ANE Tier-3 PLD K=8 rewrite succeeded (out=\(rewritten, privacy: .private))")
                    return rewritten
                }
            }

            if editTaggerModels[bucket] == nil {
                tryLoadEditTaggerBucketLocked(bucket)
            }
            if let tagger = editTaggerModels[bucket],
               let tagged = runCoreMLEditTaggerLocked(model: tagger, bucket: bucket, text: deterministicCleaned),
               !tagged.isEmpty
            {
                return tagged
            }

            return deterministicCleaned
        }
    }

    private func installMemoryPressureListener() {
        let source = DispatchSource.makeMemoryPressureSource(
            eventMask: [.warning, .critical],
            queue: aneSerialQueue
        )
        source.setEventHandler { [weak self] in
            guard let self else { return }
            let flags = source.data
            let level = flags.contains(.critical) ? "critical" : "warning"
            self.releaseLoadedResourcesLocked(reason: level)
        }
        source.resume()
        self.memoryPressureSource = source
    }

    private func releaseLoadedResourcesLocked(reason: String) {
        vadModel = nil
        streamingASRModels.removeAll()
        finalASRModels.removeAll()
        editTaggerModels.removeAll()
        polishSLMModels.removeAll()
        pingPongPools.removeAll()
        if #available(macOS 15.0, *), let store = stateStoreBox as? StatefulANESnapshotStore {
            store.streamingState = nil
            store.frozenPromptStates.removeAll()
        }
        evictedCountUnderPressure &+= 1
        logger.notice("Evicted CoreML ANE clean model pages on OS memory pressure (\(reason, privacy: .public))")
    }

    private func loadModelsLocked() {
        tryLoadVADLocked()
        for bucket in StreamingASRChunkBucket.allCases {
            tryLoadStreamingBucketLocked(bucket)
        }
        for bucket in FinalASRWindowBucket.allCases {
            tryLoadFinalBucketLocked(bucket)
        }
        for bucket in PolishTokenBucket.allCases {
            tryLoadEditTaggerBucketLocked(bucket)
            if hardwareProfile.supportsTier3SpeculativeSLM {
                tryLoadPolishSLMBucketLocked(bucket)
            }
        }
    }

    private func loadCompiledModelLocked(named bundleName: String) -> MLModel? {
        let url = modelDirectory.appendingPathComponent(bundleName, isDirectory: true)
        guard FileManager.default.fileExists(atPath: url.path) else {
            return nil
        }
        let config = hardwareProfile.makeModelConfiguration()
        do {
            return try MLModel(contentsOf: url, configuration: config)
        } catch {
            logger.error("Failed loading CoreML bundle \(bundleName, privacy: .public): \(error.localizedDescription, privacy: .public)")
            return nil
        }
    }

    private func tryLoadVADLocked() {
        guard vadModel == nil else { return }
        vadModel = loadCompiledModelLocked(named: "SileroVAD.mlmodelc")
    }

    private func tryLoadStreamingBucketLocked(_ bucket: StreamingASRChunkBucket) {
        guard streamingASRModels[bucket] == nil else { return }
        let suffix = hardwareProfile.requiresA16FP16EncoderGuard ? "lut6" : "int8"
        let primary = "ParakeetEOU120M_\(bucket.rawValue)ms_\(suffix).mlmodelc"
        let fallback = "ParakeetEOU120M_\(bucket.rawValue)ms.mlmodelc"
        if let model = loadCompiledModelLocked(named: primary) ?? loadCompiledModelLocked(named: fallback) {
            streamingASRModels[bucket] = model
            if #available(macOS 15.0, *), bucket == .ms160,
               let store = stateStoreBox as? StatefulANESnapshotStore
            {
                store.streamingState = model.makeState()
            }
        }
    }

    private func tryLoadFinalBucketLocked(_ bucket: FinalASRWindowBucket) {
        guard finalASRModels[bucket] == nil else { return }
        let suffix = hardwareProfile.requiresA16FP16EncoderGuard ? "lut6" : "int8"
        let primary = "SenseVoiceSmall_\(bucket.rawValue)s_\(suffix).mlmodelc"
        let fallback = "SenseVoiceSmall_\(bucket.rawValue)s.mlmodelc"
        if let model = loadCompiledModelLocked(named: primary) ?? loadCompiledModelLocked(named: fallback) {
            finalASRModels[bucket] = model
        }
    }

    private func tryLoadEditTaggerBucketLocked(_ bucket: PolishTokenBucket) {
        guard editTaggerModels[bucket] == nil else { return }
        editTaggerModels[bucket] = loadCompiledModelLocked(named: "EditTagger_b\(bucket.rawValue).mlmodelc")
    }

    private func tryLoadPolishSLMBucketLocked(_ bucket: PolishTokenBucket) {
        guard polishSLMModels[bucket] == nil else { return }
        let quantSuffix = hardwareProfile.slmQuantization.rawValue
        let primary = "Qwen3PolishSLM_b\(bucket.rawValue)_\(quantSuffix).mlmodelc"
        let fallback = "Qwen3PolishSLM_b\(bucket.rawValue).mlmodelc"
        guard let model = loadCompiledModelLocked(named: primary) ?? loadCompiledModelLocked(named: fallback) else {
            return
        }
        polishSLMModels[bucket] = model

        if #available(macOS 15.0, *), bucket == .tokens128,
           let store = stateStoreBox as? StatefulANESnapshotStore
        {
            for profile in ANEPolishProfile.allCases where store.frozenPromptStates[profile] == nil {
                store.frozenPromptStates[profile] = model.makeState()
            }
        }
    }

    private func acquireDMASlotLocked(channels: Int, logicalSequence: Int) throws -> IOSurfaceBC1SSlot {
        let shape = BC1SShape(channels: channels, logicalSequence: logicalSequence)
        if let existing = pingPongPools[shape] {
            return existing.nextSlot()
        }
        let created = try IOSurfacePingPongBuffer(shape: shape)
        pingPongPools[shape] = created
        return created.nextSlot()
    }

    private func runCoreMLVADLocked(model: MLModel, pcm: UnsafeBufferPointer<Float>) -> Float? {
        guard let slot = try? acquireDMASlotLocked(channels: 1, logicalSequence: pcm.count) else {
            return nil
        }
        try? slot.writeChannelMajorFP16(activeSequence: pcm.count) { _, seq in
            pcm[seq]
        }
        guard let provider = try? MLDictionaryFeatureProvider(
            dictionary: ["pcm_bc1s": MLFeatureValue(multiArray: slot.multiArray)]
        ),
        let out = try? model.prediction(from: provider),
        let probVal = out.featureValue(for: "speech_prob")?.multiArrayValue,
        probVal.count > 0
        else {
            return nil
        }
        return probVal[0].floatValue
    }

    private func runCoreMLStreamingChunkLocked(
        model: MLModel,
        bucket: StreamingASRChunkBucket,
        samples: [Float]
    ) -> String? {
        guard let slot = try? acquireDMASlotLocked(channels: 1, logicalSequence: bucket.sampleCountAt16kHz) else {
            return nil
        }
        try? slot.writeChannelMajorFP16(activeSequence: samples.count) { _, seq in
            samples[seq]
        }
        guard let provider = try? MLDictionaryFeatureProvider(
            dictionary: ["audio_bc1s": MLFeatureValue(multiArray: slot.multiArray)]
        ) else {
            return nil
        }

        let output: MLFeatureProvider?
        if #available(macOS 15.0, *),
           let store = stateStoreBox as? StatefulANESnapshotStore,
           let state = store.streamingState
        {
            output = try? model.prediction(from: provider, using: state)
        } else {
            output = try? model.prediction(from: provider)
        }
        return output?.featureValue(for: "partial_text")?.stringValue
    }

    private func runCoreMLFinalWindowLocked(
        model: MLModel,
        bucket: FinalASRWindowBucket,
        samples: [Float]
    ) -> String? {
        guard let slot = try? acquireDMASlotLocked(channels: 1, logicalSequence: bucket.sampleCountAt16kHz) else {
            return nil
        }
        try? slot.writeChannelMajorFP16(activeSequence: samples.count) { _, seq in
            samples[seq]
        }
        guard let provider = try? MLDictionaryFeatureProvider(
            dictionary: ["audio_bc1s": MLFeatureValue(multiArray: slot.multiArray)]
        ),
        let output = try? model.prediction(from: provider)
        else {
            return nil
        }
        return output.featureValue(for: "transcript_utf8")?.stringValue
    }

    private func runCoreMLEditTaggerLocked(
        model: MLModel,
        bucket: PolishTokenBucket,
        text: String
    ) -> String? {
        let utf8Bytes = Array(text.utf8.prefix(bucket.rawValue))
        guard let slot = try? acquireDMASlotLocked(channels: 1, logicalSequence: bucket.rawValue) else {
            return nil
        }
        try? slot.writeChannelMajorFP16(activeSequence: utf8Bytes.count) { _, seq in
            Float(utf8Bytes[seq])
        }
        guard let provider = try? MLDictionaryFeatureProvider(
            dictionary: ["token_ids_bc1s": MLFeatureValue(multiArray: slot.multiArray)]
        ),
        let output = try? model.prediction(from: provider)
        else {
            return nil
        }
        return output.featureValue(for: "polished_utf8")?.stringValue
    }

    private func runCoreMLSpeculativeSLMLocked(
        model: MLModel,
        bucket: PolishTokenBucket,
        instruction: String,
        selectedText: String,
        profile: ANEPolishProfile
    ) -> String? {
        let sourceTokens = selectedText.utf8.map { Int32($0) }
        let draftEngine = PromptLookupDraftEngine(sourceTokens: sourceTokens, draftK: 8)
        let promptTokens = (profile.frozenSystemPrompt + "\n" + instruction).utf8.prefix(bucket.rawValue).map { Int32($0) }
        let initialDraft = draftEngine.proposeDraft(forGeneratedPrefix: Array(promptTokens.suffix(3)))

        guard let slot = try? acquireDMASlotLocked(channels: 1, logicalSequence: bucket.rawValue) else {
            return nil
        }
        let combined = Array((promptTokens + initialDraft).prefix(bucket.rawValue))
        try? slot.writeChannelMajorFP16(activeSequence: combined.count) { _, seq in
            Float(combined[seq])
        }
        guard let provider = try? MLDictionaryFeatureProvider(
            dictionary: ["input_ids_bc1s": MLFeatureValue(multiArray: slot.multiArray)]
        ) else {
            return nil
        }

        let prediction: MLFeatureProvider?
        if #available(macOS 15.0, *),
           let store = stateStoreBox as? StatefulANESnapshotStore
        {
            let state = store.frozenPromptStates[profile] ?? model.makeState()
            store.frozenPromptStates[profile] = state
            prediction = try? model.prediction(from: provider, using: state)
        } else {
            prediction = try? model.prediction(from: provider)
        }

        guard let out = prediction else { return nil }
        if let directText = out.featureValue(for: "rewritten_utf8")?.stringValue {
            return directText
        }
        if let idxArr = out.featureValue(for: "argmax_chunk_indices")?.multiArrayValue,
           let valArr = out.featureValue(for: "argmax_chunk_values")?.multiArrayValue
        {
            let winner = InModelArgmaxReducer.decodeFromMultiArrays(
                indicesArray: idxArr,
                valuesArray: valArr,
                chunkVocabularySpan: 9_496,
                totalVocabularySize: 151_936
            )
            if let scalar = UnicodeScalar(Int(winner)), winner > 0 {
                return String(Character(scalar))
            }
        }
        return nil
    }

    private func computeSpectralEnergyVADLocked(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> Float {
        guard let base = pcm.baseAddress else { return 0.0 }
        var meanSquare: Float = 0.0
        vDSP_measqv(base, 1, &meanSquare, vDSP_Length(pcm.count))
        let rms = sqrtf(max(meanSquare, 1.0e-12))
        let dbFS = 20.0 * log10f(rms)
        if dbFS < -90.0 {
            return 0.0
        }

        if dbFS < adaptiveNoiseFloorDB {
            adaptiveNoiseFloorDB = 0.85 * adaptiveNoiseFloorDB + 0.15 * dbFS
        } else if dbFS < adaptiveNoiseFloorDB + 6.0 {
            adaptiveNoiseFloorDB = 0.995 * adaptiveNoiseFloorDB + 0.005 * dbFS
        }
        adaptiveNoiseFloorDB = min(-32.0, max(-68.0, adaptiveNoiseFloorDB))

        let snrDB = dbFS - adaptiveNoiseFloorDB
        let _ = sampleRateHz
        let logistic = 1.0 / (1.0 + expf(-(snrDB - 8.5) * 0.55))
        return min(1.0, max(0.0, logistic))
    }

    private func resampleTo16kHzIfNeeded(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> [Float] {
        guard sampleRateHz != 16_000, sampleRateHz > 0, pcm.count > 1 else {
            return Array(pcm)
        }
        let ratio = Double(sampleRateHz) / 16_000.0
        let outCount = max(1, Int(Double(pcm.count) / ratio))
        var out = [Float](repeating: 0.0, count: outCount)
        for idx in 0..<outCount {
            let srcPos = Double(idx) * ratio
            let lo = min(Int(srcPos), pcm.count - 1)
            let hi = min(lo + 1, pcm.count - 1)
            let frac = Float(srcPos - Double(lo))
            out[idx] = pcm[lo] * (1.0 - frac) + pcm[hi] * frac
        }
        return out
    }

    private func applyLanguagePreservingDeterministicPolish(
        rawText: String,
        profile: ANEPolishProfile,
        selectedText: String
    ) -> String {
        if profile == .selectedTextCommand, !selectedText.isEmpty {
            return applySelectedTextCommandHeuristic(instruction: rawText, selectedText: selectedText)
        }

        let standaloneFillers: Set<String> = ["uh", "um", "er", "ah", "hmm", "嗯", "呃", "额"]
        let words = rawText.split(whereSeparator: \.isWhitespace).map(String.init)
        var cleaned: [String] = []
        cleaned.reserveCapacity(words.count)

        var index = 0
        while index < words.count {
            let word = words[index]
            let bare = word.trimmingCharacters(in: .punctuationCharacters).lowercased()
            if standaloneFillers.contains(bare) {
                index += 1
                continue
            }
            if index + 1 < words.count {
                let nextBare = words[index + 1].trimmingCharacters(in: .punctuationCharacters).lowercased()
                if (bare == "wait" && nextBare == "no") || (bare == "no" && nextBare == "sorry") {
                    if !cleaned.isEmpty {
                        cleaned.removeLast()
                    }
                    index += 2
                    continue
                }
            }
            cleaned.append(word)
            index += 1
        }

        var joined = cleaned.joined(separator: " ")
        joined = joined
            .replacingOccurrences(of: "不对应该是", with: "")
            .replacingOccurrences(of: "说错了应该是", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)

        if profile == .codeIde || profile == .terminalCli {
            return joined
        }
        guard let first = joined.first else { return joined }
        if first.isASCII && first.isLowercase {
            joined.replaceSubrange(joined.startIndex...joined.startIndex, with: String(first).uppercased())
        }
        return joined
    }

    private func applySelectedTextCommandHeuristic(instruction: String, selectedText: String) -> String {
        let lower = instruction.lowercased()
        if lower.contains("bullet") || instruction.contains("列表") || instruction.contains("要点") {
            let sentences = selectedText
                .split(whereSeparator: { $0 == "." || $0 == "。" || $0 == "\n" || $0 == ";" })
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty }
            if !sentences.isEmpty {
                return sentences.map { "• \($0)" }.joined(separator: "\n")
            }
        }
        if lower.contains("upper") || instruction.contains("大写") {
            return selectedText.uppercased()
        }
        if lower.contains("lower") || instruction.contains("小写") {
            return selectedText.lowercased()
        }
        return selectedText
    }
}
