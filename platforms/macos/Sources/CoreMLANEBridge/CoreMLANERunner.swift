@preconcurrency import AVFoundation
import Accelerate
import CoreML
import Dispatch
import Foundation
@preconcurrency import Speech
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

/// CoreML Apple Neural Engine inference runner enforcing all 7 ANE rules on a dedicated serial DMA queue with built-in On-Device `SFSpeechRecognizer` fallback.
public final class CoreMLANERunner: @unchecked Sendable {
    public let hardwareProfile: ANEHardwareProfile
    public let modelDirectory: URL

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
        speechOverride: SpeechTranscriberOverride? = nil
    ) {
        self.hardwareProfile = hardwareProfile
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
        memoryPressureSource?.cancel()
    }

    /// Warms up CoreML ANE `.mlmodelc` bundles or resolves the built-in On-Device ANE `SFSpeechRecognizer` off the main actor.
    public func warmupModels() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            aneSerialQueue.async { [weak self] in
                guard let self else {
                    continuation.resume()
                    return
                }
                self.loadModelsLocked()
                if self.streamingASRModels.isEmpty && self.finalASRModels.isEmpty {
                    _ = self.resolveOnDeviceRecognizerLocked()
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
            return computeSpectralEnergyVADLocked(pcm: pcm, sampleRateHz: sampleRateHz)
        }
    }

    /// Resets streaming Parakeet-EOU `MLState`, active `SFSpeechAudioBufferRecognitionRequest`, and utterance PCM accumulator (`VfStreamResetFn`).
    public func resetStream() {
        aneSerialQueue.sync {
            activeSpeechSession?.cancel()
            activeSpeechSession = nil
            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            pendingStreamingPCM.removeAll(keepingCapacity: true)
            latestPartialText = ""
            speechOverride?.onReset()
            if #available(macOS 15.0, *), let store = stateStoreBox as? StatefulANESnapshotStore,
               let model = streamingASRModels[.ms160]
            {
                store.streamingState = model.makeState()
            }
        }
    }

    /// Path A Streaming ASR callback (`VfStreamPushPcmFn`): dispatches static CoreML ANE buckets or built-in On-Device ANE `SFSpeechRecognizer`.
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

    /// Path B Final Utterance ASR callback (`VfFinalTranscribeFn`): runs SenseVoiceSmall `{5s, 15s}` bucket or seals On-Device ANE `SFSpeechRecognizer`.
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
            if let session = activeSpeechSession {
                activeSpeechSession = nil
                accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                session.request.endAudio()
                session.hypothesisBox.waitForCompletion(timeoutMillis: 75)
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
        var candidates: [Locale] = [Locale.current]
        for lang in Locale.preferredLanguages.prefix(4) {
            candidates.append(Locale(identifier: lang))
        }
        candidates.append(Locale(identifier: "en-US"))
        candidates.append(Locale(identifier: "zh-CN"))
        candidates.append(Locale(identifier: "zh-TW"))

        for locale in candidates {
            if let recognizer = SFSpeechRecognizer(locale: locale),
               recognizer.supportsOnDeviceRecognition
            {
                recognizer.queue = speechCallbackQueue
                recognizer.defaultTaskHint = .dictation
                fallbackSpeechRecognizer = recognizer
                return recognizer
            }
        }
        if let recognizer = SFSpeechRecognizer(locale: Locale.current)
            ?? SFSpeechRecognizer(locale: Locale(identifier: "en-US"))
        {
            recognizer.queue = speechCallbackQueue
            recognizer.defaultTaskHint = .dictation
            fallbackSpeechRecognizer = recognizer
            return recognizer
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
            request.requiresOnDeviceRecognition = true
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
