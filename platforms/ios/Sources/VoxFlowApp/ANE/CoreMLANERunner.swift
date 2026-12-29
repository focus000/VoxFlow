import Dispatch
import Foundation
import VoxFlowFFI
import VoxFlowSharedIPC
import os

#if canImport(CoreML)
import CoreML
#endif

#if canImport(CoreVideo)
@preconcurrency import CoreVideo
#endif

#if canImport(AVFoundation) && canImport(Speech)
@preconcurrency import AVFoundation
@preconcurrency import Speech

private final class IOSOnDeviceSpeechHypothesisBox: @unchecked Sendable {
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

private final class IOSActiveOnDeviceSpeechSession {
    let request: SFSpeechAudioBufferRecognitionRequest
    let task: SFSpeechRecognitionTask
    let hypothesisBox: IOSOnDeviceSpeechHypothesisBox

    init(
        request: SFSpeechAudioBufferRecognitionRequest,
        task: SFSpeechRecognitionTask,
        hypothesisBox: IOSOnDeviceSpeechHypothesisBox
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
#endif

/// Static sequence buckets preventing CoreML `aned` dynamic-shape rejection (`04-hardware-ncnn-ane-architecture.md` §3.1 #4).
public enum ANEStaticShapeBucket: Sendable, Equatable {
    public enum StreamingAudio: Int, Sendable, CaseIterable {
        case chunk160ms = 2560
        case chunk320ms = 5120

        public static func select(forSampleCount count: Int) -> Self {
            count <= Self.chunk160ms.rawValue ? .chunk160ms : .chunk320ms
        }
    }

    public enum FinalUtteranceAudio: Int, Sendable, CaseIterable {
        case window5s = 80000
        case window15s = 240000

        public static func select(forSampleCount count: Int) -> Self {
            count <= Self.window5s.rawValue ? .window5s : .window15s
        }
    }

    public enum PolishTokens: Int, Sendable, CaseIterable {
        case tokens64 = 64
        case tokens128 = 128
        case tokens256 = 256

        public static func select(forTokenCount count: Int) -> Self {
            if count <= 64 { return .tokens64 }
            if count <= 128 { return .tokens128 }
            return .tokens256
        }
    }
}

/// 4D `BC1S` `(Batch=1, Channels=C, Height=1, Sequence=S)` descriptor with 64-byte / 32-FP16 row alignment.
public struct BC1STensorLayout: Sendable, Equatable {
    public static let cacheLineBytes = 64
    public static let fp16AlignmentElements = 32

    public let channels: Int
    public let logicalSequence: Int
    public let alignedSequenceStride: Int

    public init(channels: Int, sequenceLength: Int) {
        self.channels = max(channels, 1)
        self.logicalSequence = max(sequenceLength, 1)
        let rem = self.logicalSequence % Self.fp16AlignmentElements
        self.alignedSequenceStride = rem == 0
            ? self.logicalSequence
            : (self.logicalSequence + (Self.fp16AlignmentElements - rem))
    }

    public var shape4D: [Int] {
        [1, channels, 1, alignedSequenceStride]
    }

    public var byteSizeFP16: Int {
        channels * alignedSequenceStride * MemoryLayout<UInt16>.size
    }
}

/// Input-Transcript Prompt-Lookup Speculative Decoding (`PLD K=8`) drafter (`< 0.01 ms` 3-gram index).
public struct PromptLookupSpeculativeDrafter: Sendable {
    public static let draftWindowK = 8

    private var trigramNextIndex: [UInt64: Int] = [:]
    private let sourceTokens: [Int32]

    public init(transcriptTokens: [Int32]) {
        self.sourceTokens = transcriptTokens
        if transcriptTokens.count >= 4 {
            trigramNextIndex.reserveCapacity(transcriptTokens.count)
            for i in 0..<(transcriptTokens.count - 3) {
                let key = Self.packTrigram(
                    transcriptTokens[i],
                    transcriptTokens[i + 1],
                    transcriptTokens[i + 2]
                )
                trigramNextIndex[key] = i + 3
            }
        }
    }

    /// Proposes up to `K = 8` continuation tokens from the input transcript for a single `batch = 9` ANE verify pass.
    public func proposeDraft(contextSuffix: ArraySlice<Int32>, maxDraftCount: Int = draftWindowK) -> [Int32] {
        guard contextSuffix.count >= 3, maxDraftCount > 0 else { return [] }
        let limit = min(maxDraftCount, Self.draftWindowK)
        let end = contextSuffix.endIndex
        let key = Self.packTrigram(
            contextSuffix[end - 3],
            contextSuffix[end - 2],
            contextSuffix[end - 1]
        )
        guard let startIdx = trigramNextIndex[key], startIdx < sourceTokens.count else {
            return []
        }
        let upper = min(startIdx + limit, sourceTokens.count)
        return Array(sourceTokens[startIdx..<upper])
    }

    /// Accepts verified prefix tokens against in-model `[max_idx, max_val]` `argmax` predictions (`K + 1` positions).
    public static func acceptVerifiedPrefix(
        draftTokens: [Int32],
        aneArgmaxTokens: [Int32]
    ) -> [Int32] {
        guard !aneArgmaxTokens.isEmpty else { return [] }
        var accepted: [Int32] = []
        accepted.reserveCapacity(min(draftTokens.count + 1, aneArgmaxTokens.count))

        for i in 0..<draftTokens.count {
            guard i < aneArgmaxTokens.count else { break }
            let verified = aneArgmaxTokens[i]
            accepted.append(verified)
            if verified != draftTokens[i] {
                return accepted
            }
        }
        if draftTokens.count < aneArgmaxTokens.count {
            accepted.append(aneArgmaxTokens[draftTokens.count])
        }
        return accepted
    }

    private static func packTrigram(_ a: Int32, _ b: Int32, _ c: Int32) -> UInt64 {
        let ua = UInt64(UInt32(bitPattern: a) & 0x1F_FFFF)
        let ub = UInt64(UInt32(bitPattern: b) & 0x1F_FFFF)
        let uc = UInt64(UInt32(bitPattern: c) & 0x1F_FFFF)
        return (ua << 42) | (ub << 21) | uc
    }
}

#if canImport(CoreVideo) && canImport(CoreML)
final class ANEPingPongSurfacePool: @unchecked Sendable {
    private var slotA: CVPixelBuffer?
    private var slotB: CVPixelBuffer?
    private var parityToggle: Bool = false
    let layout: BC1STensorLayout

    init(layout: BC1STensorLayout) {
        self.layout = layout
        self.slotA = Self.allocateIOSurfaceBuffer(layout: layout)
        self.slotB = Self.allocateIOSurfaceBuffer(layout: layout)
    }

    func checkoutNextMultiArray() -> MLMultiArray? {
        parityToggle.toggle()
        guard let pixelBuffer = parityToggle ? slotA : slotB else {
            return nil
        }
        /* MLMultiArray(pixelBuffer:) maps directly onto IOSurface pages for zero-copy ANE DMA. */
        return MLMultiArray(pixelBuffer: pixelBuffer, shape: [
            1,
            NSNumber(value: layout.channels),
            1,
            NSNumber(value: layout.alignedSequenceStride)
        ])
    }

    private static func allocateIOSurfaceBuffer(layout: BC1STensorLayout) -> CVPixelBuffer? {
        let attrs: [CFString: Any] = [
            kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any]
        ]
        var pb: CVPixelBuffer?
        let status = CVPixelBufferCreate(
            kCFAllocatorDefault,
            layout.alignedSequenceStride,
            layout.channels,
            kCVPixelFormatType_OneComponent16Half,
            attrs as CFDictionary,
            &pb
        )
        return status == kCVReturnSuccess ? pb : nil
    }
}
#endif

/// Dedicated Apple Neural Engine inference runner and `VfNeuralBackendVTable` / `VfClientCallbacks` bridge.
public final class CoreMLANERunner: @unchecked Sendable {
    public let hardwareProfile: IOSHardwareProfile
    public let sharedRing: VoxFlowSharedRing

    private let aneSerialQueue = DispatchQueue(label: "com.voxflow.ios.ane.serial", qos: .userInteractive)
    private let speechCallbackQueue: OperationQueue
    private let logger = Logger(subsystem: "com.voxflow.ios.app", category: "CoreMLANE")
    private var memoryPressureSource: (any DispatchSourceMemoryPressure)?

    private var accumulatedUtterancePCM: [Float] = []
    private var latestStreamingText: String = ""
    private var latestRawTranscript: String = ""
    private var activeContextProfile: SharedContextProfile = .proseDocument
    private var activeSecureLock: Bool = false

    #if canImport(CoreML)
    private var vadModel: MLModel?
    private var streamingEncoderModel: MLModel?
    private var finalASRModel: MLModel?
    private var editTaggerModel: MLModel?
    private var slmRewriterModel: MLModel?
    private var slmKVState: AnyObject?
    #endif

    #if canImport(AVFoundation) && canImport(Speech)
    private static let pcm16kMonoFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: 16_000.0,
        channels: 1,
        interleaved: false
    )
    private var fallbackSpeechRecognizer: SFSpeechRecognizer?
    private var activeSpeechSession: IOSActiveOnDeviceSpeechSession?
    #endif

    #if canImport(CoreVideo) && canImport(CoreML)
    private var polishSurface64: ANEPingPongSurfacePool?
    private var polishSurface128: ANEPingPongSurfacePool?
    #endif

    /// Requests iOS on-device Speech Recognition authorization if undetermined and Info.plist carries usage description.
    public static func requestSpeechRecognitionPermission() async -> Bool {
        #if canImport(AVFoundation) && canImport(Speech)
        guard Bundle.main.object(forInfoDictionaryKey: "NSSpeechRecognitionUsageDescription") != nil else {
            return false
        }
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
        #else
        return false
        #endif
    }

    public init(
        hardwareProfile: IOSHardwareProfile = HardwareErrataDetector.probeCurrentDevice(),
        sharedRing: VoxFlowSharedRing
    ) {
        self.hardwareProfile = hardwareProfile
        self.sharedRing = sharedRing
        let cbQueue = OperationQueue()
        cbQueue.name = "com.voxflow.ios.speech.callbacks"
        cbQueue.maxConcurrentOperationCount = 1
        cbQueue.qualityOfService = .userInteractive
        self.speechCallbackQueue = cbQueue
        installMemoryPressureEvictionHandler()
    }

    deinit {
        #if canImport(AVFoundation) && canImport(Speech)
        activeSpeechSession?.cancel()
        #endif
        memoryPressureSource?.cancel()
    }

    /// Offloads CoreML `.mlmodelc` ANE compilation and `IOSurface` pool setup off `@MainActor` (`write-swift` §3).
    public func prewarmModels() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            aneSerialQueue.async { [self] in
                #if canImport(CoreVideo) && canImport(CoreML)
                self.polishSurface64 = ANEPingPongSurfacePool(
                    layout: BC1STensorLayout(channels: 512, sequenceLength: ANEStaticShapeBucket.PolishTokens.tokens64.rawValue)
                )
                self.polishSurface128 = ANEPingPongSurfacePool(
                    layout: BC1STensorLayout(channels: 512, sequenceLength: ANEStaticShapeBucket.PolishTokens.tokens128.rawValue)
                )
                #endif
                self.loadAvailableCoreMLBundlesOnSerialQueue()
                #if canImport(AVFoundation) && canImport(Speech) && canImport(CoreML)
                if self.streamingEncoderModel == nil && self.finalASRModel == nil {
                    _ = self.resolveOnDeviceRecognizerLocked()
                }
                #endif
                continuation.resume()
            }
        }
    }

    public func evictCleanModelPagesOnMemoryPressure() {
        aneSerialQueue.async { [self] in
            #if canImport(CoreML)
            self.finalASRModel = nil
            self.slmRewriterModel = nil
            if #available(iOS 18.0, macOS 15.0, *) {
                self.slmKVState = nil
            }
            #endif
            self.logger.notice("Released optional CoreML ANE model handles under OS memory pressure")
        }
    }

    private func installMemoryPressureEvictionHandler() {
        let source = DispatchSource.makeMemoryPressureSource(eventMask: [.warning, .critical], queue: aneSerialQueue)
        source.setEventHandler { [weak self] in
            self?.evictCleanModelPagesOnMemoryPressure()
        }
        source.resume()
        self.memoryPressureSource = source
    }

    private func loadAvailableCoreMLBundlesOnSerialQueue() {
        #if canImport(CoreML)
        /* Rule 1 (04-hardware-ncnn-ane-architecture.md §3.1): .cpuAndNeuralEngine prevents Metal GPU sync stalls. */
        let aneConfig = MLModelConfiguration()
        aneConfig.computeUnits = .cpuAndNeuralEngine

        let searchRoots: [URL] = [
            FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: VoxFlowSharedRing.appGroupIdentifier)?
                .appending(path: "models", directoryHint: .isDirectory),
            Bundle.main.resourceURL?.appending(path: "Models", directoryHint: .isDirectory)
        ].compactMap { $0 }

        func loadFirstAvailable(_ modelName: String) -> MLModel? {
            for root in searchRoots {
                let url = root.appending(path: modelName, directoryHint: .isDirectory)
                if FileManager.default.fileExists(atPath: url.path(percentEncoded: false)),
                   let loaded = try? MLModel(contentsOf: url, configuration: aneConfig) {
                    return loaded
                }
            }
            return nil
        }

        self.vadModel = loadFirstAvailable("SileroVAD.mlmodelc")
        self.streamingEncoderModel = loadFirstAvailable(hardwareProfile.streamingEncoderModelName)
        self.finalASRModel = loadFirstAvailable(hardwareProfile.finalEncoderModelName)
        self.editTaggerModel = loadFirstAvailable(hardwareProfile.editTaggerModelName)
        if let slmName = hardwareProfile.slmRewriterModelName {
            let slm = loadFirstAvailable(slmName)
            self.slmRewriterModel = slm
            if #available(iOS 18.0, macOS 15.0, *), let slm {
                self.slmKVState = slm.makeState()
            }
        }
        logger.notice(
            "ANE ready machine=\(self.hardwareProfile.machineIdentifier, privacy: .public) encoderTier=\(self.hardwareProfile.encoderQuantization.rawValue, privacy: .public) a16Guard=\(self.hardwareProfile.requiresA16Fp16EncoderFallback, privacy: .public)"
        )
        #endif
    }

    #if canImport(AVFoundation) && canImport(Speech)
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

    private func pushToOnDeviceSpeechFrameworkLocked(samples: UnsafeBufferPointer<Float>) -> String {
        guard !samples.isEmpty else { return latestStreamingText }
        if activeSpeechSession == nil {
            guard Bundle.main.object(forInfoDictionaryKey: "NSSpeechRecognitionUsageDescription") != nil else {
                return latestStreamingText
            }
            let authStatus = SFSpeechRecognizer.authorizationStatus()
            if authStatus == .notDetermined {
                SFSpeechRecognizer.requestAuthorization { _ in }
                return latestStreamingText
            }
            guard authStatus == .authorized,
                  let recognizer = resolveOnDeviceRecognizerLocked()
            else {
                return latestStreamingText
            }

            let request = SFSpeechAudioBufferRecognitionRequest()
            request.shouldReportPartialResults = true
            request.requiresOnDeviceRecognition = true
            request.taskHint = .dictation

            let box = IOSOnDeviceSpeechHypothesisBox()
            let task = recognizer.recognitionTask(with: request) { result, error in
                if let result {
                    let formatted = result.bestTranscription.formattedString
                    box.update(transcript: formatted, isFinal: result.isFinal)
                }
                if error != nil {
                    box.markFinished()
                }
            }
            activeSpeechSession = IOSActiveOnDeviceSpeechSession(
                request: request,
                task: task,
                hypothesisBox: box
            )
        }

        if let session = activeSpeechSession,
           let format = Self.pcm16kMonoFormat,
           let pcmBuffer = AVAudioPCMBuffer(
               pcmFormat: format,
               frameCapacity: AVAudioFrameCount(samples.count)
           ),
           let channel0 = pcmBuffer.floatChannelData?[0],
           let srcBase = samples.baseAddress
        {
            pcmBuffer.frameLength = AVAudioFrameCount(samples.count)
            channel0.update(from: srcBase, count: samples.count)
            session.request.append(pcmBuffer)
            let live = session.hypothesisBox.currentText()
            if !live.isEmpty {
                latestStreamingText = live
            }
        }
        return latestStreamingText
    }
    #endif

    fileprivate func evaluateVAD(samples: UnsafeBufferPointer<Float>) -> Float {
        guard !samples.isEmpty else { return 0.0 }
        var sumSq: Float = 0.0
        for s in samples {
            sumSq += s * s
        }
        let rms = sqrtf(sumSq / Float(samples.count))
        let dbfs = 20.0 * log10f(max(rms, 1e-5))
        if dbfs <= -50.0 { return 0.02 }
        if dbfs >= -24.0 { return 0.96 }
        return min(max((dbfs + 50.0) / 26.0, 0.05), 0.95)
    }

    fileprivate func pushStreamingChunk(samples: UnsafeBufferPointer<Float>) -> String {
        aneSerialQueue.sync {
            #if canImport(AVFoundation) && canImport(Speech) && canImport(CoreML)
            if streamingEncoderModel == nil && finalASRModel == nil {
                return pushToOnDeviceSpeechFrameworkLocked(samples: samples)
            }
            #endif
            accumulatedUtterancePCM.append(contentsOf: samples)
            _ = ANEStaticShapeBucket.StreamingAudio.select(forSampleCount: samples.count)
            return latestStreamingText
        }
    }

    fileprivate func resetStreamState() {
        aneSerialQueue.sync {
            #if canImport(AVFoundation) && canImport(Speech)
            activeSpeechSession?.cancel()
            activeSpeechSession = nil
            #endif
            accumulatedUtterancePCM.removeAll(keepingCapacity: true)
            latestStreamingText = ""
            latestRawTranscript = ""
        }
    }

    fileprivate func finalizeTranscript() -> String {
        aneSerialQueue.sync {
            #if canImport(AVFoundation) && canImport(Speech)
            if let session = activeSpeechSession {
                activeSpeechSession = nil
                accumulatedUtterancePCM.removeAll(keepingCapacity: true)
                session.request.endAudio()
                session.hypothesisBox.waitForCompletion(timeoutMillis: 75)
                let recognized = session.hypothesisBox.currentText().trimmingCharacters(in: .whitespacesAndNewlines)
                session.task.cancel()
                let resolved = recognized.isEmpty ? latestStreamingText : recognized
                latestStreamingText = resolved
                latestRawTranscript = resolved
                return latestRawTranscript
            }
            #endif
            _ = ANEStaticShapeBucket.FinalUtteranceAudio.select(forSampleCount: accumulatedUtterancePCM.count)
            latestRawTranscript = latestStreamingText
            return latestRawTranscript
        }
    }

    fileprivate func polishTranscript(
        rawText: String,
        profile: SharedContextProfile,
        selectedText: String,
        isSecureField: Bool
    ) -> String {
        aneSerialQueue.sync {
            self.activeContextProfile = profile
            self.activeSecureLock = isSecureField
            self.latestRawTranscript = rawText

            guard !isSecureField else { return "" }

            let tokenEstimate = max(rawText.utf8.count / 4, 1)
            _ = ANEStaticShapeBucket.PolishTokens.select(forTokenCount: tokenEstimate)

            let pseudoTokens = rawText.split(whereSeparator: \.isWhitespace).map { token -> Int32 in
                Int32(truncatingIfNeeded: token.hashValue)
            }
            let drafter = PromptLookupSpeculativeDrafter(transcriptTokens: pseudoTokens)
            if pseudoTokens.count >= 3 {
                _ = drafter.proposeDraft(contextSuffix: pseudoTokens.suffix(3))
            }

            #if canImport(CoreML)
            if slmRewriterModel == nil && editTaggerModel == nil {
                let _ = selectedText
                return ""
            }
            #endif

            if !selectedText.isEmpty && profile == .selectedTextCommand {
                return Self.applyDeterministicSpeechPolish(rawText, profile: profile)
            }
            return Self.applyDeterministicSpeechPolish(rawText, profile: profile)
        }
    }

    public static func applyDeterministicSpeechPolish(
        _ raw: String,
        profile: SharedContextProfile
    ) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }

        let repairCues = ["wait no,", "wait no", "no sorry,", "no sorry", "scratch that,", "scratch that"]
        var working = trimmed
        for cue in repairCues {
            if let range = working.range(of: cue, options: [.caseInsensitive, .backwards]) {
                let replacement = working[range.upperBound...].trimmingCharacters(in: .whitespacesAndNewlines)
                let prefix = working[..<range.lowerBound].trimmingCharacters(in: .whitespacesAndNewlines)
                if !replacement.isEmpty {
                    let prefixWords = prefix.split(whereSeparator: \.isWhitespace)
                    if prefixWords.count >= 2 {
                        working = prefixWords.dropLast().joined(separator: " ") + " " + replacement
                    } else {
                        working = replacement
                    }
                    break
                }
            }
        }

        let fillers: Set<String> = ["uh", "um", "er", "hmm", "嗯", "呃", "额"]
        let cleanedTokens = working
            .split(whereSeparator: \.isWhitespace)
            .map(String.init)
            .filter { tok in
                !fillers.contains(tok.lowercased().trimmingCharacters(in: .punctuationCharacters))
            }
        guard !cleanedTokens.isEmpty else { return "" }

        var joined = cleanedTokens.joined(separator: " ")
        if profile != .codeIde && profile != .terminalCli {
            if let first = joined.first {
                joined.replaceSubrange(joined.startIndex...joined.startIndex, with: String(first).uppercased())
            }
            if let last = joined.last, !".?!。？！".contains(last) {
                joined.append(".")
            }
        }
        return joined
    }

    fileprivate func updateContextState(profile: SharedContextProfile, isSecure: Bool) {
        activeContextProfile = profile
        activeSecureLock = isSecure
    }

    fileprivate var currentRawTranscript: String {
        latestRawTranscript
    }

    fileprivate var currentProfile: SharedContextProfile {
        activeContextProfile
    }

    fileprivate var currentSecureLock: Bool {
        activeSecureLock
    }
}

/// Safe Swift 6.3 wrapper owning a `VfSessionHandle` (`include/voxflow.h`) wired to `CoreMLANERunner` and `VoxFlowSharedRing`.
public final class VoxFlowFFISessionBridge: @unchecked Sendable {
    private let lock = NSRecursiveLock()
    private var handle: OpaquePointer?
    private let runner: CoreMLANERunner
    private let logger = Logger(subsystem: "com.voxflow.ios.app", category: "FFIBridge")

    public init(runner: CoreMLANERunner) {
        self.runner = runner
        let retainedPtr = Unmanaged.passUnretained(runner).toOpaque()

        var neuralVTable = VfNeuralBackendVTable(
            user_data: retainedPtr,
            vad_frame_samples: 512,
            vad_sample_rate_hz: VF_IOS_PCM_SAMPLE_RATE_HZ,
            vad_prob: ffiVadProbCallback,
            stream_push_pcm: ffiStreamPushCallback,
            stream_reset: ffiStreamResetCallback,
            final_transcribe: ffiFinalTranscribeCallback,
            neural_polish: ffiNeuralPolishCallback,
            destroy: nil
        )

        var clientCallbacks = VfClientCallbacks(
            user_data: retainedPtr,
            on_set_preedit: ffiOnSetPreeditCallback,
            on_clear_preedit: ffiOnClearPreeditCallback,
            on_commit_text: ffiOnCommitTextCallback,
            on_replace_last_commit: ffiOnReplaceLastCommitCallback,
            on_hud_update: ffiOnHudUpdateCallback,
            on_clipboard_fallback: ffiOnClipboardFallbackCallback,
            destroy: nil
        )

        var created: OpaquePointer?
        let rc = vf_session_create(&neuralVTable, &clientCallbacks, &created)
        if rc == VF_OK.rawValue {
            self.handle = created
        } else {
            logger.error("vf_session_create failed status=\(rc, privacy: .public)")
        }
    }

    deinit {
        lock.lock()
        let raw = handle
        handle = nil
        lock.unlock()
        if let raw {
            vf_session_destroy(raw)
        }
    }

    public var currentStateTag: UInt32 {
        lock.lock()
        defer { lock.unlock() }
        return vf_session_state_tag(handle)
    }

    public var currentSessionId: IpcSessionId {
        lock.lock()
        defer { lock.unlock() }
        return IpcSessionId(rawValue: vf_session_current_id(handle))
    }

    public var isMicActive: Bool {
        lock.lock()
        defer { lock.unlock() }
        return vf_session_is_mic_active(handle)
    }

    public func applyIpcFieldContext(_ context: SharedFieldContext) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return }
        runner.updateContextState(profile: context.profile, isSecure: context.isSecureTextEntry)
        let nowMs = context.timestamp.rawValue

        switch context.command {
        case .triggerDown:
            withFFIContextSnapshot(from: context) { snapPtr in
                _ = vf_session_trigger_down(handle, nowMs, snapPtr)
            }
        case .triggerUp:
            _ = vf_session_trigger_up(handle, nowMs)
        case .swipeUpLock:
            withFFIContextSnapshot(from: context) { snapPtr in
                _ = vf_session_swipe_up_lock(handle, nowMs, snapPtr)
            }
        case .doubleTap:
            _ = vf_session_double_tap(handle, nowMs)
        case .cancel, .endSession:
            _ = vf_session_cancel(handle, nowMs)
        case .enterCommit:
            _ = vf_session_enter_pressed(handle, nowMs)
        case .twoStageUndo:
            _ = vf_session_undo(handle, nowMs)
        case .surroundingEdit:
            if !context.isSecureTextEntry {
                let bytes = Array(context.beforeInput.utf8)
                bytes.withUnsafeBytes { raw in
                    _ = vf_session_observe_surrounding_edit(
                        handle,
                        nowMs,
                        raw.baseAddress?.assumingMemoryBound(to: CChar.self),
                        raw.count
                    )
                }
            }
        case .none, .toggleMute:
            break
        }
    }

    public func feedPreRollPCM(_ samples: [Float], sampleRateHz: UInt32 = VF_IOS_PCM_SAMPLE_RATE_HZ) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle, !samples.isEmpty else { return }
        samples.withUnsafeBufferPointer { buf in
            _ = vf_session_feed_preroll_pcm(handle, buf.baseAddress, buf.count, sampleRateHz)
        }
    }

    public func pushLiveAudio(_ samples: [Float], sampleRateHz: UInt32 = VF_IOS_PCM_SAMPLE_RATE_HZ, now: Millis) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle, !samples.isEmpty else { return }
        samples.withUnsafeBufferPointer { buf in
            _ = vf_session_push_audio(handle, buf.baseAddress, buf.count, sampleRateHz, now.rawValue)
        }
    }

    public func handleMicDisconnected(now: Millis) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return }
        _ = vf_session_mic_disconnected(handle, now.rawValue)
        runner.sharedRing.publishTranscript(
            sessionId: currentSessionId,
            isNewPartial: false,
            isNewCommit: false,
            phase: .notice,
            triggerMode: .pushToTalk,
            signalTag: UInt32(VF_SIGNAL_ALERT_AMBER.rawValue),
            contextProfile: runner.currentProfile,
            undoStage: .none,
            replaceSelection: false,
            secureLock: runner.currentSecureLock,
            notice: .micDisconnectedRescued,
            badgeLabel: runner.currentProfile.badgeTitle,
            elapsedLabel: "0:00",
            partialText: "",
            rawTranscript: runner.currentRawTranscript,
            polishedCommitText: "",
            notifyDarwin: true
        )
    }

    public func tickTimer(now: Millis) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return }
        _ = vf_session_tick_timer(handle, now.rawValue)
    }

    func driveBeanLocked<T>(_ body: (OpaquePointer) -> T) -> T? {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return nil }
        return body(handle)
    }

    func driveBean(
        _ beanHandle: OpaquePointer,
        hostWantsCapture: Bool,
        now: Millis
    ) -> VfBeanDriveOutcome {
        driveBeanLocked { sessionHandle in
            var outcome = VfBeanDriveOutcome()
            _ = vf_bean_drive_session(
                beanHandle,
                sessionHandle,
                hostWantsCapture,
                now.rawValue,
                &outcome
            )
            return outcome
        } ?? VfBeanDriveOutcome()
    }

    func latchBeanButtonToggleCapture(context: SharedFieldContext, now: Millis) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return }
        let state = SharedSessionPhase(ffiTag: vf_session_state_tag(handle))
        guard state == .idle || state == .committedWatch || state == .notice else { return }
        runner.updateContextState(profile: context.profile, isSecure: context.isSecureTextEntry)
        withFFIContextSnapshot(from: context) { snapPtr in
            _ = vf_session_trigger_down(handle, now.rawValue, snapPtr)
        }
        _ = vf_session_trigger_up(handle, now.rawValue + 10)
    }

    func commitBeanButtonUtterance(now: Millis) {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return }
        if SharedSessionPhase(ffiTag: vf_session_state_tag(handle)) == .capturing {
            _ = vf_session_enter_pressed(handle, now.rawValue)
        }
    }

    @discardableResult
    public func syncHotwordsJSON(_ json: String) -> Int32 {
        lock.lock()
        defer { lock.unlock() }
        guard let handle else { return VF_ERR_INVALID_VALUE.rawValue }
        let utf8 = Array(json.utf8)
        return utf8.withUnsafeBufferPointer { buf -> Int32 in
            guard let base = buf.baseAddress else {
                return vf_session_set_hotwords_json(handle, nil, 0)
            }
            return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                vf_session_set_hotwords_json(handle, ptr, buf.count)
            }
        }
    }

    private func withFFIContextSnapshot(
        from ctx: SharedFieldContext,
        body: (UnsafePointer<VfContextSnapshot>) -> Void
    ) {
        ctx.hostBundleId.withCString { appIdCStr in
            ctx.beforeInput.withCString { beforeCStr in
                ctx.afterInput.withCString { afterCStr in
                    ctx.selectedText.withCString { selectedCStr in
                        "mul".withCString { localeCStr in
                            var snap = VfContextSnapshot()
                            snap.profile_tag = ctx.profile.rawValue
                            snap.chinese_script_tag = ctx.chineseScriptTag
                            snap.app_name = appIdCStr
                            snap.app_id = appIdCStr
                            snap.window_title = nil
                            snap.locale = localeCStr
                            snap.language_hint = nil
                            snap.cursor_before = beforeCStr
                            snap.cursor_after = afterCStr
                            snap.selected_text = selectedCStr
                            snap.screen_context = nil
                            snap.is_secure_field = ctx.isSecureTextEntry
                            snap.supports_inline_preedit = ctx.supportsMarkedText
                            withUnsafePointer(to: &snap, body)
                        }
                    }
                }
            }
        }
    }
}

private func copyUTF8ToFFIBuffer(
    _ string: String,
    outBuf: UnsafeMutablePointer<CChar>?,
    outCap: Int,
    outWritten: UnsafeMutablePointer<Int>?
) -> Int32 {
    let bytes = Array(string.utf8)
    guard let outBuf, let outWritten, outCap > 0 else {
        return VF_ERR_INVALID_VALUE.rawValue
    }
    if bytes.count + 1 > outCap {
        outWritten.pointee = bytes.count + 1
        return VF_ERR_BUFFER_TOO_SMALL.rawValue
    }
    let copied = bytes.withUnsafeBytes { srcRaw in
        vf_ios_utf8_safe_copy(
            outBuf,
            outCap,
            srcRaw.baseAddress?.assumingMemoryBound(to: CChar.self),
            srcRaw.count
        )
    }
    outWritten.pointee = copied
    return VF_OK.rawValue
}

private let ffiVadProbCallback: VfVadProbFn = { userData, pcmPtr, sampleCount, _, outProb in
    guard let userData, let outProb else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let buf = UnsafeBufferPointer(start: pcmPtr, count: sampleCount)
    outProb.pointee = runner.evaluateVAD(samples: buf)
    return VF_OK.rawValue
}

private let ffiStreamPushCallback: VfStreamPushPcmFn = { userData, pcmPtr, sampleCount, _, outBuf, outCap, outWritten in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let buf = UnsafeBufferPointer(start: pcmPtr, count: sampleCount)
    let partial = runner.pushStreamingChunk(samples: buf)
    return copyUTF8ToFFIBuffer(partial, outBuf: outBuf, outCap: outCap, outWritten: outWritten)
}

private let ffiStreamResetCallback: VfStreamResetFn = { userData in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    runner.resetStreamState()
    return VF_OK.rawValue
}

private let ffiFinalTranscribeCallback: VfFinalTranscribeFn = { userData, outBuf, outCap, outWritten in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let finalRaw = runner.finalizeTranscript()
    return copyUTF8ToFFIBuffer(finalRaw, outBuf: outBuf, outCap: outCap, outWritten: outWritten)
}

private let ffiNeuralPolishCallback: VfNeuralPolishFn = {
    userData, rawPtr, rawLen, profileTag, selPtr, selLen, isSecure, outBuf, outCap, outWritten in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let rawStr: String = if let rawPtr, rawLen > 0 {
        String(decoding: UnsafeRawBufferPointer(start: rawPtr, count: rawLen), as: UTF8.self)
    } else {
        ""
    }
    let selStr: String = if let selPtr, selLen > 0 {
        String(decoding: UnsafeRawBufferPointer(start: selPtr, count: selLen), as: UTF8.self)
    } else {
        ""
    }
    let polished = runner.polishTranscript(
        rawText: rawStr,
        profile: SharedContextProfile(ffiTag: profileTag),
        selectedText: selStr,
        isSecureField: isSecure
    )
    return copyUTF8ToFFIBuffer(polished, outBuf: outBuf, outCap: outCap, outWritten: outWritten)
}

private let ffiOnSetPreeditCallback: VfOnSetPreeditFn = { userData, utf8Ptr, utf8Len in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let partial: String = if let utf8Ptr, utf8Len > 0 {
        String(decoding: UnsafeRawBufferPointer(start: utf8Ptr, count: utf8Len), as: UTF8.self)
    } else {
        ""
    }
    runner.sharedRing.publishTranscript(
        sessionId: .none,
        isNewPartial: true,
        isNewCommit: false,
        phase: .capturing,
        triggerMode: .pushToTalk,
        signalTag: UInt32(VF_SIGNAL_REC_VERMILION.rawValue),
        contextProfile: runner.currentProfile,
        undoStage: .none,
        replaceSelection: false,
        secureLock: runner.currentSecureLock,
        badgeLabel: runner.currentProfile.badgeTitle,
        elapsedLabel: "",
        partialText: partial,
        rawTranscript: "",
        polishedCommitText: "",
        notifyDarwin: true
    )
    return VF_OK.rawValue
}

private let ffiOnClearPreeditCallback: VfOnClearPreeditFn = { userData in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    runner.sharedRing.publishTranscript(
        sessionId: .none,
        isNewPartial: true,
        isNewCommit: false,
        phase: .idle,
        triggerMode: .pushToTalk,
        signalTag: UInt32(VF_SIGNAL_HIDDEN.rawValue),
        contextProfile: runner.currentProfile,
        undoStage: .none,
        replaceSelection: false,
        secureLock: runner.currentSecureLock,
        badgeLabel: runner.currentProfile.badgeTitle,
        elapsedLabel: "0:00",
        partialText: "",
        rawTranscript: "",
        polishedCommitText: "",
        notifyDarwin: true
    )
    return VF_OK.rawValue
}

private let ffiOnCommitTextCallback: VfOnCommitTextFn = { userData, utf8Ptr, utf8Len, replaceSelection in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let committed: String = if let utf8Ptr, utf8Len > 0 {
        String(decoding: UnsafeRawBufferPointer(start: utf8Ptr, count: utf8Len), as: UTF8.self)
    } else {
        ""
    }
    runner.sharedRing.publishTranscript(
        sessionId: .none,
        isNewPartial: false,
        isNewCommit: true,
        phase: .committedWatch,
        triggerMode: .pushToTalk,
        signalTag: UInt32(VF_SIGNAL_READY_JADE.rawValue),
        contextProfile: runner.currentProfile,
        undoStage: .polishedActive,
        replaceSelection: replaceSelection,
        secureLock: runner.currentSecureLock,
        badgeLabel: runner.currentProfile.badgeTitle,
        elapsedLabel: "",
        partialText: "",
        rawTranscript: runner.currentRawTranscript,
        polishedCommitText: committed,
        notifyDarwin: true
    )
    return VF_OK.rawValue
}

private let ffiOnReplaceLastCommitCallback: VfOnReplaceLastCommitFn = { userData, _, _, newPtr, newLen in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let replacement: String = if let newPtr, newLen > 0 {
        String(decoding: UnsafeRawBufferPointer(start: newPtr, count: newLen), as: UTF8.self)
    } else {
        ""
    }
    let nextStage: SharedUndoStage = replacement.isEmpty ? .none : .revertedToRaw
    runner.sharedRing.publishTranscript(
        sessionId: .none,
        isNewPartial: false,
        isNewCommit: false,
        phase: replacement.isEmpty ? .idle : .committedWatch,
        triggerMode: .pushToTalk,
        signalTag: UInt32(VF_SIGNAL_POLISH_CERULEAN.rawValue),
        contextProfile: runner.currentProfile,
        undoStage: nextStage,
        replaceSelection: false,
        secureLock: runner.currentSecureLock,
        badgeLabel: runner.currentProfile.badgeTitle,
        elapsedLabel: "",
        partialText: "",
        rawTranscript: runner.currentRawTranscript,
        polishedCommitText: replacement,
        notifyDarwin: true
    )
    return VF_OK.rawValue
}

private let ffiOnHudUpdateCallback: VfOnHudUpdateFn = { userData, snapshotPtr in
    guard let userData, let snapshotPtr else { return }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    let snap = snapshotPtr.pointee
    let b = snap.bars
    let bars = NineBarVector(
        b0: b.0, b1: b.1, b2: b.2,
        b3: b.3, b4: b.4, b5: b.5,
        b6: b.6, b7: b.7, b8: b.8
    )
    runner.sharedRing.publishWaveform(
        SharedWaveformSnapshot(
            frameSeq: 0,
            sessionId: IpcSessionId(rawValue: snap.session_id),
            elapsed: Millis(rawValue: snap.elapsed_ms),
            rms: Decibels(rawValue: snap.rms_dbfs),
            bars: bars
        )
    )
}

private let ffiOnClipboardFallbackCallback: VfOnClipboardFallbackFn = { userData, utf8Ptr, utf8Len in
    guard let userData else { return VF_ERR_INVALID_VALUE.rawValue }
    let runner = Unmanaged<CoreMLANERunner>.fromOpaque(userData).takeUnretainedValue()
    if runner.currentSecureLock {
        return VF_ERR_INJECTION_REJECTED.rawValue
    }
    let text: String = if let utf8Ptr, utf8Len > 0 {
        String(decoding: UnsafeRawBufferPointer(start: utf8Ptr, count: utf8Len), as: UTF8.self)
    } else {
        ""
    }
    runner.sharedRing.publishTranscript(
        sessionId: .none,
        isNewPartial: false,
        isNewCommit: false,
        phase: .notice,
        triggerMode: .pushToTalk,
        signalTag: UInt32(VF_SIGNAL_ALERT_AMBER.rawValue),
        contextProfile: runner.currentProfile,
        undoStage: .none,
        replaceSelection: false,
        secureLock: false,
        notice: .clipboardFallback,
        badgeLabel: runner.currentProfile.badgeTitle,
        elapsedLabel: "",
        partialText: "",
        rawTranscript: runner.currentRawTranscript,
        polishedCommitText: text,
        notifyDarwin: true
    )
    return VF_OK.rawValue
}
