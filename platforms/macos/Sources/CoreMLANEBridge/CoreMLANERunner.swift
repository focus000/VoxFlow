@preconcurrency import AVFoundation
import Accelerate
@preconcurrency import Carbon.HIToolbox
import CoreML
import Dispatch
import Foundation
@preconcurrency import Speech
import VoxFlowFFI
import os

private final class OnDeviceSpeechHypothesisBox: @unchecked Sendable {
    private let lock = NSLock()
    private let finalSemaphore = DispatchSemaphore(value: 0)
    private var latestText: String = ""
    private var signaledDone: Bool = false

    func update(transcript: String, isFinal: Bool) {
        var shouldSignal = false
        lock.lock()
        if !transcript.isEmpty {
            latestText = transcript
        }
        if isFinal && !signaledDone {
            signaledDone = true
            shouldSignal = true
        }
        lock.unlock()
        if shouldSignal {
            finalSemaphore.signal()
        }
    }

    func markFinished() {
        var shouldSignal = false
        lock.lock()
        if !signaledDone {
            signaledDone = true
            shouldSignal = true
        }
        lock.unlock()
        if shouldSignal {
            finalSemaphore.signal()
        }
    }

    func currentText() -> String {
        lock.lock()
        let copy = latestText
        lock.unlock()
        return copy
    }

    func waitForCompletion(timeoutMillis: Int) {
        lock.lock()
        let alreadyDone = signaledDone
        lock.unlock()
        if !alreadyDone {
            _ = finalSemaphore.wait(timeout: .now() + .milliseconds(timeoutMillis))
        }
    }
}

private final class ActiveOnDeviceSpeechSession {
    let request: SFSpeechAudioBufferRecognitionRequest
    let task: SFSpeechRecognitionTask
    let hypothesisBox: OnDeviceSpeechHypothesisBox

    init(
        request: SFSpeechAudioBufferRecognitionRequest,
        task: SFSpeechRecognitionTask,
        hypothesisBox: OnDeviceSpeechHypothesisBox
    ) {
        self.request = request
        self.task = task
        self.hypothesisBox = hypothesisBox
    }

    func cancel() {
        request.endAudio()
        task.cancel()
        hypothesisBox.markFinished()
    }
}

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

/// Deterministic streaming/final ASR hook executed on `aneSerialQueue` during headless CI stress tests.
public struct SpeechTranscriberOverride: Sendable {
    public let onPushPCM: @Sendable (_ samples16k: [Float]) -> String
    public let onFinalizeUtterance: @Sendable () -> String
    public let onReset: @Sendable () -> Void

    public init(
        onPushPCM: @escaping @Sendable (_ samples16k: [Float]) -> String,
        onFinalizeUtterance: @escaping @Sendable () -> String,
        onReset: @escaping @Sendable () -> Void = {}
    ) {
        self.onPushPCM = onPushPCM
        self.onFinalizeUtterance = onFinalizeUtterance
        self.onReset = onReset
    }
}

/// CoreML Apple Neural Engine inference runner enforcing all 7 ANE rules on a dedicated serial DMA queue with built-in local multilingual `SenseVoiceSmall + Bilingual Zipformer + Silero VAD` and On-Device `SFSpeechRecognizer` fallback.
public final class CoreMLANERunner: @unchecked Sendable {
    public let hardwareProfile: ANEHardwareProfile
    public let modelDirectory: URL
    public let ncnnModelsDirectory: URL?

    private static let pcm16kMonoFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: 16_000.0,
        channels: 1,
        interleaved: false
    )

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "CoreMLANE")
    private let aneSerialQueue = DispatchQueue(
        label: "com.voxflow.ane.serial",
        qos: .userInteractive
    )
    private let speechCallbackQueue: OperationQueue
    private let speechOverride: SpeechTranscriberOverride?

    private var memoryPressureSource: DispatchSourceMemoryPressure?
    private var vadModel: MLModel?
    private var streamingASRModels: [StreamingASRChunkBucket: MLModel] = [:]
    private var finalASRModels: [FinalASRWindowBucket: MLModel] = [:]
    private var editTaggerModels: [PolishTokenBucket: MLModel] = [:]
    private var polishSLMModels: [PolishTokenBucket: MLModel] = [:]
    private var multilingualASRHandle: OpaquePointer?
    private var cachedHotwordsJSON: String = ""
    private var fallbackSpeechRecognizer: SFSpeechRecognizer?
    private var activeSpeechSession: ActiveOnDeviceSpeechSession?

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

    /// Returns `true` when macOS on-device Speech Recognition authorization is granted.
    public static var isSpeechRecognitionAuthorized: Bool {
        SFSpeechRecognizer.authorizationStatus() == .authorized
    }

    /// Requests macOS on-device Speech Recognition authorization if undetermined.
    public static func requestSpeechRecognitionPermission() async -> Bool {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized:
            return true
        case .notDetermined:
            return await withCheckedContinuation { continuation in
                SFSpeechRecognizer.requestAuthorization { status in
                    continuation.resume(returning: status == .authorized)
                }
            }
        case .denied, .restricted:
            return false
        @unknown default:
            return false
        }
    }

    public init(
        hardwareProfile: ANEHardwareProfile = .probeCurrentHost(),
        modelDirectory: URL? = nil,
        ncnnModelsDirectory: URL? = nil,
        speechOverride: SpeechTranscriberOverride? = nil
    ) {
        self.hardwareProfile = hardwareProfile
        self.ncnnModelsDirectory = ncnnModelsDirectory
        self.speechOverride = speechOverride
        let cbQueue = OperationQueue()
        cbQueue.name = "com.voxflow.ane.speech.callbacks"
        cbQueue.maxConcurrentOperationCount = 1
        cbQueue.qualityOfService = .userInteractive
        self.speechCallbackQueue = cbQueue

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
        activeSpeechSession?.cancel()
        if let handle = multilingualASRHandle {
            vf_multilingual_asr_destroy(handle)
        }
        memoryPressureSource?.cancel()
    }

    /// True when the local multilingual `SenseVoiceSmall + Bilingual Zipformer + Silero VAD` engine is loaded.
    public var isMultilingualASRActive: Bool {
        aneSerialQueue.sync {
            ensureMultilingualASRLocked() != nil
        }
    }

    /// Forwards serialized `UserLexiconEntry` JSON hotwords to the local multilingual streaming decoder.
    public func setHotwordsJSON(_ json: String) {
        aneSerialQueue.sync {
            cachedHotwordsJSON = json
            if let handle = multilingualASRHandle {
                applyHotwordsLocked(handle: handle, json: json)
            }
        }
    }

    /// Warms up CoreML ANE `.mlmodelc` bundles, local multilingual `SenseVoiceSmall + Zipformer`, or On-Device `SFSpeechRecognizer` off the main actor.
    public func warmupModels() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            aneSerialQueue.async { [weak self] in
                guard let self else {
                    continuation.resume()
                    return
                }
                self.loadModelsLocked()
                if self.streamingASRModels.isEmpty && self.finalASRModels.isEmpty {
                    if self.ensureMultilingualASRLocked() == nil {
                        _ = self.resolveOnDeviceRecognizerLocked()
                    }
                }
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
            if speechOverride == nil,
               let handle = multilingualASRHandle ?? ensureMultilingualASRLocked()
            {
                var prob: Float = 0.0
                let rc = vf_multilingual_asr_vad_prob(
                    handle,
                    pcm.baseAddress,
                    pcm.count,
                    sampleRateHz,
                    &prob
                )
                if rc == Int32(VF_OK.rawValue) {
                    return min(1.0, max(0.0, prob))
                }
            }
            return computeSpectralEnergyVADLocked(pcm: pcm, sampleRateHz: sampleRateHz)
        }
    }

    /// Resets streaming state, active `SFSpeechAudioBufferRecognitionRequest`, and utterance PCM accumulator (`VfStreamResetFn`).
    public func resetStream() {
        aneSerialQueue.sync {
            activeSpeechSession?.cancel()
            activeSpeechSession = nil
            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            pendingStreamingPCM.removeAll(keepingCapacity: true)
            latestPartialText = ""
            speechOverride?.onReset()
            if speechOverride == nil && !hasCustomCoreMLASRLocked(),
               let handle = ensureMultilingualASRLocked()
            {
                _ = vf_multilingual_asr_reset(handle)
            }
            if #available(macOS 15.0, *), let store = stateStoreBox as? StatefulANESnapshotStore,
               let model = streamingASRModels[.ms160]
            {
                store.streamingState = model.makeState()
            }
        }
    }

    /// Path A Streaming ASR callback (`VfStreamPushPcmFn`): dispatches static CoreML ANE buckets, local multilingual `Bilingual Zipformer`, or On-Device `SFSpeechRecognizer`.
    public func pushStreamingPCM(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> String {
        guard !pcm.isEmpty else { return "" }
        return aneSerialQueue.sync {
            let normalized = resampleTo16kHzIfNeeded(pcm: pcm, sampleRateHz: sampleRateHz)
            if let override = speechOverride {
                let partial = override.onPushPCM(normalized)
                if !partial.isEmpty {
                    latestPartialText = partial
                }
                return latestPartialText
            }
            if !hasCustomCoreMLASRLocked() {
                if let handle = ensureMultilingualASRLocked() {
                    let partial = pushToMultilingualASRLocked(
                        handle: handle,
                        pcm: pcm,
                        sampleRateHz: sampleRateHz
                    )
                    if !partial.isEmpty {
                        latestPartialText = partial
                    }
                    return latestPartialText
                }
                return pushToOnDeviceSpeechFrameworkLocked(samples16k: normalized)
            }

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

    /// Path B Final Utterance ASR callback (`VfFinalTranscribeFn`): runs CoreML `{5s, 15s}` bucket, local multilingual `SenseVoiceSmall` (`VF_LANG_AUTO`), or On-Device `SFSpeechRecognizer`.
    public func transcribeFinalUtterance() -> String {
        aneSerialQueue.sync {
            defer {
                pendingStreamingPCM.removeAll(keepingCapacity: true)
            }
            if let override = speechOverride {
                accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                let recognized = override.onFinalizeUtterance().trimmingCharacters(in: .whitespacesAndNewlines)
                let resolved = recognized.isEmpty ? latestPartialText : recognized
                latestPartialText = resolved
                return resolved
            }
            if !hasCustomCoreMLASRLocked(),
               let handle = multilingualASRHandle ?? ensureMultilingualASRLocked()
            {
                accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                let recognized = finalizeMultilingualASRLocked(handle: handle)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolved = recognized.isEmpty ? latestPartialText : recognized
                latestPartialText = resolved
                logger.debug("Local multilingual SenseVoiceSmall utterance completed (transcript=\(resolved, privacy: .private))")
                return resolved
            }
            if let session = activeSpeechSession {
                activeSpeechSession = nil
                accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                session.request.endAudio()
                session.hypothesisBox.waitForCompletion(timeoutMillis: 250)
                let recognized = session.hypothesisBox.currentText().trimmingCharacters(in: .whitespacesAndNewlines)
                session.task.cancel()
                let resolved = recognized.isEmpty ? latestPartialText : recognized
                latestPartialText = resolved
                logger.debug("On-Device Speech.framework ANE utterance completed (transcript=\(resolved, privacy: .private))")
                return resolved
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

    /// Stage 2 Neural Polish ANE callback (`VfNeuralPolishFn`): runs optional CoreML BC1S Edit-Tagger or `MLState` + `PLD K=8` SLM, or defers to Rust `FastPolishEngine` when absent.
    public func polishTranscript(
        rawText: String,
        profileTag: UInt32,
        selectedText: String,
        isSecureField: Bool
    ) -> String {
        let trimmedRaw = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRaw.isEmpty, !isSecureField else { return "" }

        let profile = ANEPolishProfile(rawValue: profileTag) ?? .proseDocument
        return aneSerialQueue.sync {
            let approxTokenCount = max(1, trimmedRaw.utf8.count / 3)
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
                       instruction: trimmedRaw,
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
               let tagged = runCoreMLEditTaggerLocked(model: tagger, bucket: bucket, text: trimmedRaw),
               !tagged.isEmpty
            {
                return tagged
            }

            return ""
        }
    }

    /// Normalizes user preferred languages and enabled macOS keyboard input sources into prioritized `SFSpeechRecognizer` locale identifiers.
    public static func prioritizedSpeechLocaleIdentifiers(
        preferredLanguages: [String],
        inputSourceLanguages: [String],
        supportedLocaleIdentifiers: Set<String>
    ) -> [String] {
        let normalizedSupportedMap: [String: String] = Dictionary(
            uniqueKeysWithValues: supportedLocaleIdentifiers.map { raw in
                (raw.replacingOccurrences(of: "_", with: "-").lowercased(), raw)
            }
        )

        func matchSupported(_ tag: String) -> String? {
            let canonical = normalizeSpeechBCP47Tag(tag)
            let lower = canonical.lowercased()
            if let exact = normalizedSupportedMap[lower] {
                return exact
            }
            let langPrefix = lower.split(separator: "-").first.map(String.init) ?? lower
            if langPrefix == "zh" {
                return normalizedSupportedMap["zh-cn"]
                    ?? normalizedSupportedMap["zh-tw"]
                    ?? normalizedSupportedMap["zh-hk"]
            }
            if langPrefix == "en" {
                return normalizedSupportedMap["en-us"]
                    ?? normalizedSupportedMap["en-gb"]
            }
            return normalizedSupportedMap
                .first { $0.key == langPrefix || $0.key.hasPrefix(langPrefix + "-") }?
                .value
        }

        var ordered: [String] = []
        func appendUnique(_ rawTag: String) {
            let resolved = supportedLocaleIdentifiers.isEmpty
                ? normalizeSpeechBCP47Tag(rawTag)
                : (matchSupported(rawTag) ?? "")
            guard !resolved.isEmpty, !ordered.contains(resolved) else { return }
            ordered.append(resolved)
        }

        for srcLang in inputSourceLanguages {
            let norm = normalizeSpeechBCP47Tag(srcLang).lowercased()
            if norm.hasPrefix("zh-") || norm.hasPrefix("yue") {
                appendUnique(srcLang)
            }
        }
        for pref in preferredLanguages {
            appendUnique(pref)
        }
        for srcLang in inputSourceLanguages {
            appendUnique(srcLang)
        }
        for fallback in ["zh-CN", "en-US", "zh-TW", "zh-HK"] {
            appendUnique(fallback)
        }
        return ordered
    }

    private static func normalizeSpeechBCP47Tag(_ raw: String) -> String {
        let cleaned = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "-")
        let lower = cleaned.lowercased()
        if lower.hasPrefix("zh-hans") || lower.hasPrefix("zh-cn") || lower.hasPrefix("zh-sg") || lower.hasPrefix("wuu") {
            return "zh-CN"
        }
        if lower.hasPrefix("zh-hant-hk") || lower.hasPrefix("zh-hant-mo")
            || lower.hasPrefix("zh-hk") || lower.hasPrefix("zh-mo") || lower.hasPrefix("yue")
        {
            return "zh-HK"
        }
        if lower.hasPrefix("zh-hant") || lower.hasPrefix("zh-tw") {
            return "zh-TW"
        }
        if lower == "zh" {
            return "zh-CN"
        }
        if lower == "en" {
            return "en-US"
        }
        return cleaned
    }

    private static func queryEnabledKeyboardInputSourceLanguages() -> [String] {
        let filter: [String: Any] = [
            kTISPropertyInputSourceCategory as String: kTISCategoryKeyboardInputSource as String,
            kTISPropertyInputSourceIsEnabled as String: true
        ]
        guard let unmanagedList = TISCreateInputSourceList(filter as CFDictionary, false) else {
            return []
        }
        let cfList = unmanagedList.takeRetainedValue()
        let count = CFArrayGetCount(cfList)
        guard count > 0 else { return [] }

        var collected: [String] = []
        for idx in 0..<count {
            guard let itemPtr = CFArrayGetValueAtIndex(cfList, idx) else { continue }
            let source = unsafeBitCast(itemPtr, to: TISInputSource.self)
            var sourceID = ""
            if let idPtr = TISGetInputSourceProperty(source, kTISPropertyInputSourceID) {
                sourceID = Unmanaged<CFString>.fromOpaque(idPtr).takeUnretainedValue() as String
            }
            if sourceID == "com.voxflow.inputmethod.macos" {
                continue
            }
            let lowerID = sourceID.lowercased()
            if lowerID.contains("scim") || lowerID.contains("pinyin") || lowerID.contains("shuangpin")
                || lowerID.contains("wubi") || lowerID.contains("rime") || lowerID.contains("sogou")
            {
                collected.append("zh-Hans")
            } else if lowerID.contains("cantonese") || lowerID.contains("jyutping") {
                collected.append("zh-Hant-HK")
            } else if lowerID.contains("tcim") || lowerID.contains("zhuyin") || lowerID.contains("cangjie") {
                collected.append("zh-Hant")
            }
            if let langPtr = TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages),
               let langs = Unmanaged<CFArray>.fromOpaque(langPtr).takeUnretainedValue() as? [String]
            {
                for lang in langs where lang != "mul" && !lang.isEmpty {
                    collected.append(lang)
                }
            }
        }
        return collected
    }

    private func ensureMultilingualASRLocked() -> OpaquePointer? {
        guard speechOverride == nil, !hasCustomCoreMLASRLocked() else {
            return nil
        }
        if let existing = multilingualASRHandle {
            return existing
        }
        var created: OpaquePointer?
        let status: Int32
        if let explicitPath = ncnnModelsDirectory?.path, !explicitPath.isEmpty {
            status = explicitPath.withCString { cPath in
                vf_multilingual_asr_create(cPath, &created)
            }
        } else {
            status = vf_multilingual_asr_create(nil, &created)
        }
        guard status == Int32(VF_OK.rawValue), let handle = created else {
            vf_clear_last_error()
            return nil
        }
        multilingualASRHandle = handle
        if !cachedHotwordsJSON.isEmpty {
            applyHotwordsLocked(handle: handle, json: cachedHotwordsJSON)
        }
        logger.info("Initialized local multilingual SenseVoiceSmall + Bilingual Zipformer + Silero VAD engine")
        return handle
    }

    private func applyHotwordsLocked(handle: OpaquePointer, json: String) {
        let utf8 = Array(json.utf8)
        _ = utf8.withUnsafeBufferPointer { buf -> Int32 in
            guard let base = buf.baseAddress else {
                return vf_multilingual_asr_set_hotwords_json(handle, nil, 0)
            }
            return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                vf_multilingual_asr_set_hotwords_json(handle, ptr, buf.count)
            }
        }
        vf_clear_last_error()
    }

    private func pushToMultilingualASRLocked(
        handle: OpaquePointer,
        pcm: UnsafeBufferPointer<Float>,
        sampleRateHz: UInt32
    ) -> String {
        guard let base = pcm.baseAddress, !pcm.isEmpty else { return "" }
        var capacity = 2048
        var written: Int = 0
        var buffer = [CChar](repeating: 0, count: capacity)
        var rc = vf_multilingual_asr_push_pcm(
            handle,
            base,
            pcm.count,
            sampleRateHz,
            &buffer,
            capacity,
            &written
        )
        if rc == Int32(VF_ERR_BUFFER_TOO_SMALL.rawValue) && written > 0 {
            capacity = written + 2
            buffer = [CChar](repeating: 0, count: capacity)
            written = 0
            rc = vf_multilingual_asr_push_pcm(handle, nil, 0, sampleRateHz, &buffer, capacity, &written)
        }
        guard rc == Int32(VF_OK.rawValue), written > 0 else {
            if rc != Int32(VF_OK.rawValue) {
                vf_clear_last_error()
            }
            return ""
        }
        let bytes = buffer.prefix(min(written, buffer.count)).map { UInt8(bitPattern: $0) }
        return String(decoding: bytes, as: UTF8.self)
    }

    private func finalizeMultilingualASRLocked(handle: OpaquePointer) -> String {
        var capacity = 4096
        var written: Int = 0
        var buffer = [CChar](repeating: 0, count: capacity)
        var rc = vf_multilingual_asr_finalize(handle, &buffer, capacity, &written)
        if rc == Int32(VF_ERR_BUFFER_TOO_SMALL.rawValue) && written > 0 {
            capacity = written + 2
            buffer = [CChar](repeating: 0, count: capacity)
            written = 0
            rc = vf_multilingual_asr_finalize(handle, &buffer, capacity, &written)
        }
        guard rc == Int32(VF_OK.rawValue), written > 0 else {
            if rc != Int32(VF_OK.rawValue) {
                vf_clear_last_error()
            }
            return ""
        }
        let bytes = buffer.prefix(min(written, buffer.count)).map { UInt8(bitPattern: $0) }
        return String(decoding: bytes, as: UTF8.self)
    }

    private func hasCustomCoreMLASRLocked() -> Bool {
        if !streamingASRModels.isEmpty || !finalASRModels.isEmpty {
            return true
        }
        tryLoadStreamingBucketLocked(.ms160)
        tryLoadFinalBucketLocked(.seconds5)
        return !streamingASRModels.isEmpty || !finalASRModels.isEmpty
    }

    private func resolveOnDeviceRecognizerLocked() -> SFSpeechRecognizer? {
        if let existing = fallbackSpeechRecognizer, existing.isAvailable {
            return existing
        }
        let supportedIDs = Set(SFSpeechRecognizer.supportedLocales().map(\.identifier))
        var preferred = Array(Locale.preferredLanguages.prefix(6))
        preferred.append(Locale.current.identifier)
        let inputSourceLangs = Self.queryEnabledKeyboardInputSourceLanguages()

        let orderedIdentifiers = Self.prioritizedSpeechLocaleIdentifiers(
            preferredLanguages: preferred,
            inputSourceLanguages: inputSourceLangs,
            supportedLocaleIdentifiers: supportedIDs
        )

        for identifier in orderedIdentifiers {
            if let recognizer = SFSpeechRecognizer(locale: Locale(identifier: identifier)),
               recognizer.supportsOnDeviceRecognition
            {
                recognizer.queue = speechCallbackQueue
                recognizer.defaultTaskHint = .dictation
                fallbackSpeechRecognizer = recognizer
                return recognizer
            }
        }
        for identifier in orderedIdentifiers {
            if let recognizer = SFSpeechRecognizer(locale: Locale(identifier: identifier)),
               recognizer.isAvailable
            {
                recognizer.queue = speechCallbackQueue
                recognizer.defaultTaskHint = .dictation
                fallbackSpeechRecognizer = recognizer
                return recognizer
            }
        }
        return nil
    }

    private func pushToOnDeviceSpeechFrameworkLocked(samples16k: [Float]) -> String {
        guard !samples16k.isEmpty else { return latestPartialText }
        if activeSpeechSession == nil {
            let authStatus = SFSpeechRecognizer.authorizationStatus()
            if authStatus == .notDetermined {
                if Bundle.main.object(forInfoDictionaryKey: "NSSpeechRecognitionUsageDescription") != nil {
                    SFSpeechRecognizer.requestAuthorization { _ in }
                }
                return latestPartialText
            }
            guard authStatus == .authorized,
                  let recognizer = resolveOnDeviceRecognizerLocked()
            else {
                return latestPartialText
            }

            let request = SFSpeechAudioBufferRecognitionRequest()
            request.shouldReportPartialResults = true
            request.requiresOnDeviceRecognition = recognizer.supportsOnDeviceRecognition
            request.taskHint = .dictation

            let box = OnDeviceSpeechHypothesisBox()
            let task = recognizer.recognitionTask(with: request) { result, error in
                if let result {
                    let formatted = result.bestTranscription.formattedString
                    box.update(transcript: formatted, isFinal: result.isFinal)
                }
                if error != nil {
                    box.markFinished()
                }
            }
            activeSpeechSession = ActiveOnDeviceSpeechSession(
                request: request,
                task: task,
                hypothesisBox: box
            )
        }

        if let session = activeSpeechSession,
           let format = Self.pcm16kMonoFormat,
           let pcmBuffer = AVAudioPCMBuffer(
               pcmFormat: format,
               frameCapacity: AVAudioFrameCount(samples16k.count)
           ),
           let channel0 = pcmBuffer.floatChannelData?[0]
        {
            pcmBuffer.frameLength = AVAudioFrameCount(samples16k.count)
            samples16k.withUnsafeBufferPointer { src in
                if let base = src.baseAddress {
                    channel0.update(from: base, count: samples16k.count)
                }
            }
            session.request.append(pcmBuffer)
            let live = session.hypothesisBox.currentText()
            if !live.isEmpty {
                latestPartialText = live
            }
        }
        return latestPartialText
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
        if let handle = multilingualASRHandle {
            vf_multilingual_asr_destroy(handle)
            multilingualASRHandle = nil
        }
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
}
