@preconcurrency import AVFoundation
import Accelerate
@preconcurrency import Carbon.HIToolbox
@preconcurrency import CoreML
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

/// Verified local speech execution backend currently servicing `CoreMLANERunner`.
public enum ANEBackendKind: Sendable, Equatable {
    case downloadingModels
    case warmingUpCoreMLANE
    case coremlANE
    case ncnnSIMD
    case speechFrameworkFallback
}

/// Runtime backend telemetry snapshot surfaced in the macOS Menu Bar and Welcome Card.
public struct ANERuntimeStatus: Sendable, Equatable {
    public let backendKind: ANEBackendKind
    public let chipGeneration: SiliconChipGeneration

    public init(backendKind: ANEBackendKind, chipGeneration: SiliconChipGeneration) {
        self.backendKind = backendKind
        self.chipGeneration = chipGeneration
    }

    /// True iff `SenseVoiceSmall_int8.mlmodelc` is actively verified and executing on the Apple Neural Engine.
    public var isCoreMLANEActive: Bool {
        backendKind == .coremlANE
    }

    /// Truthful single-line summary rendered in `VoxMenuBarDropdownView` and `ZeroConfigWelcomeCardView`.
    public var menuBarSummary: String {
        switch backendKind {
        case .downloadingModels:
            return "Engine: Downloading Local Speech Models…"
        case .warmingUpCoreMLANE:
            return "Engine: \(chipGeneration.rawValue) CoreML ANE · Preparing Neural Engine…"
        case .coremlANE:
            return "Engine: \(chipGeneration.rawValue) CoreML ANE · SenseVoiceSmall + Qwen3-0.6B (100% Local)"
        case .ncnnSIMD:
            return "Engine: ncnn SIMD · SenseVoiceSmall + Qwen3-0.6B INT8 (100% Local)"
        case .speechFrameworkFallback:
            return "Engine: On-Device Speech · Apple Speech (100% Local)"
        }
    }
}

/// Result of stride-safe `ctc_logits` argmax scanning with IEEE-754 `NaN`/`Inf` hardware guard verification.
public enum SenseVoiceLogitsScanResult: Sendable, Equatable {
    case ok([Int])
    case nanOrInfiniteDetected
    case invalidShape
}

/// Active editor scene tags matching `VfContextProfileTag` in `include/voxflow.h`.
public enum ANEPolishProfile: UInt32, CaseIterable, Sendable, Equatable {
    case proseDocument = 0
    case codeIde = 1
    case terminalCli = 2
    case chatMessaging = 3
    case email = 4
    case selectedTextCommand = 5

    /// Concise scene instruction prefix used by speculative token-bucket SLM evaluation.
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

/// Deterministic streaming/final ASR and optional SLM hook executed on `aneSerialQueue` during headless CI stress tests.
public struct SpeechTranscriberOverride: Sendable {
    public let onPushPCM: @Sendable (_ samples16k: [Float]) -> String
    public let onFinalizeUtterance: @Sendable () -> String
    public let onReset: @Sendable () -> Void
    public let onPolishSLM: (@Sendable (_ rawText: String, _ backendTag: UInt32, _ profileTag: UInt32, _ selectedText: String) -> String)?

    public init(
        onPushPCM: @escaping @Sendable (_ samples16k: [Float]) -> String,
        onFinalizeUtterance: @escaping @Sendable () -> String,
        onReset: @escaping @Sendable () -> Void = {},
        onPolishSLM: (@Sendable (_ rawText: String, _ backendTag: UInt32, _ profileTag: UInt32, _ selectedText: String) -> String)? = nil
    ) {
        self.onPushPCM = onPushPCM
        self.onFinalizeUtterance = onFinalizeUtterance
        self.onReset = onReset
        self.onPolishSLM = onPolishSLM
    }
}

private struct SenseVoiceCoreMLPipeline: @unchecked Sendable {
    let directory: URL
    let preprocessor: MLModel
    let encoderInt8: MLModel
    let vocabulary: [String]
    let encoderBuckets: [Int]
}

private enum SenseVoiceCoreMLInferenceOutcome {
    case decoded(String)
    case nanDetected
    case failed
}

private enum SenseVoicePipelineLoadResult {
    case ready(SenseVoiceCoreMLPipeline)
    case nanDetected
    case failed
}

private enum CoreMLWarmupPhase: Sendable, Equatable {
    case notStarted
    case warmingUp
    case finished
}

/// CoreML Apple Neural Engine inference runner executing `SenseVoicePreprocessor.mlmodelc` (FP32 CPU) + `SenseVoiceSmall_int8.mlmodelc` (INT8/FP16 ANE) + `silero-vad-unified-256ms-v6.2.1.mlmodelc` (stateful FP16/FP32 ANE) on Apple Silicon with bucket-128 finite-logit hardware verification, falling back seamlessly to `ncnn` SIMD or On-Device `SFSpeechRecognizer`.
public final class CoreMLANERunner: @unchecked Sendable {
    public static let senseVoiceVocabularySize = 25_055
    public static let senseVoiceFeatureDim = 560
    public static let senseVoiceQueryTokenFrames = 4
    public static let senseVoiceMinWaveformSamples = 3_200
    public static let senseVoiceMaxWaveformSamples = 480_000
    public static let senseVoiceStreamingMinStepSamples = 4_800
    public static let nonStreamingNaturalCutSamples16k = 14 * 16_000
    public static let nonStreamingPauseCutSamples16k = 6_144
    public static let nonStreamingHardMaxSamples16k = 26 * 16_000
    public static let nonStreamingValleySearchStartSamples16k = 18 * 16_000
    public static let nonStreamingValleyWindowSamples16k = 1_536
    public static let senseVoiceWarmupBucketFrames = 128
    public static let senseVoiceMaxANEBucketFrames = 1_024
    public static let senseVoiceDefaultBuckets: [Int] = [128, 256, 512, 1_024]
    public static let senseVoiceWaveformScale: Float = 32_768.0
    public static let senseVoiceLanguageAutoID: Int32 = 0
    public static let senseVoiceTextNormWithITNID: Int32 = 14
    public static let sileroVADWindowSamples = 512
    public static let sileroVADUnifiedBundleName = "silero-vad-unified-256ms-v6.2.1.mlmodelc"
    public static let sileroVADContextSamples = 64
    public static let sileroVADChunkSamples = 4_096
    public static let sileroVADUnifiedInputSamples = 4_160
    public static let sileroVADStateDim = 128
    public static let sileroVADSilenceRMSGate: Float = 0.0018
    public static let senseVoiceMinSpeechRMSGate: Float = 0.00035
    public static let sileroVADSelfTestMaxSilenceProb: Float = 0.15

    public static let requiredCoreMLRelativeFiles: [String] = [
        "SenseVoicePreprocessor.mlmodelc/coremldata.bin",
        "SenseVoicePreprocessor.mlmodelc/model.mil",
        "SenseVoicePreprocessor.mlmodelc/weights/weight.bin",
        "SenseVoiceSmall_int8.mlmodelc/coremldata.bin",
        "SenseVoiceSmall_int8.mlmodelc/model.mil",
        "SenseVoiceSmall_int8.mlmodelc/weights/weight.bin",
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/coremldata.bin",
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/metadata.json",
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/model.mil",
        "silero-vad-unified-256ms-v6.2.1.mlmodelc/weights/weight.bin",
        "vocab.json",
        "qwen3-0.6b-ane/vocab.json",
        "qwen3-0.6b-ane/merges.txt",
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/coremldata.bin",
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/model.mil",
        "qwen3-0.6b-ane/qwen_embeddings.mlmodelc/weights/weight.bin",
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/coremldata.bin",
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/model.mil",
        "qwen3-0.6b-ane/qwen_FFN_PF_lut6_chunk_01of01.mlmodelc/weights/weight.bin",
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/coremldata.bin",
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/model.mil",
        "qwen3-0.6b-ane/qwen_lm_head_lut6.mlmodelc/weights/weight.bin"
    ]

    public static let requiredNcnnRelativeFiles: [String] = [
        "silero-vad/silero.ncnn.param",
        "silero-vad/silero.ncnn.bin",
        "sense-voice-int8/model.ncnn.param",
        "sense-voice-int8/model.ncnn.bin",
        "sense-voice-int8/tokens.txt",
        "qwen3-0.6b-int8/model.json",
        "qwen3-0.6b-int8/vocab.txt",
        "qwen3-0.6b-int8/merges.txt",
        "qwen3-0.6b-int8/qwen3_embed_token.ncnn.param",
        "qwen3-0.6b-int8/qwen3_embed_token.ncnn.bin",
        "qwen3-0.6b-int8/qwen3_proj_out.ncnn.param",
        "qwen3-0.6b-int8/qwen3_decoder.ncnn.param",
        "qwen3-0.6b-int8/qwen3_decoder.ncnn.bin"
    ]

    private struct DebugRuntimeState: Sendable {
        var asrModelOverrideRaw: UInt32 = 0
        var qwenPolishModeRaw: UInt32 = 0
        var qwenBackendOverrideRaw: UInt32 = 0
        var explicitNcnnModelsDirectory: URL?
        var latestVADProbability: Float = 0.0
        var asrBackendUsed: String = "Idle"
        var asrLatencyMs: Double = 0.0
        var polishEngineUsed: String = "Idle"
        var polishLatencyMs: Double = 0.0
        var qwenOutputText: String? = nil
        var suppressCaptureForSecureField: Bool = false
        var inFlightPipelinePCM: [Float] = []
        var lastSealedPipelinePCM: [Float] = []
        var lastSealedRawTranscript: String = ""
    }

    public let hardwareProfile: ANEHardwareProfile
    public let modelDirectory: URL

    /// Resolved `ncnn` comparison model bundle directory (`~/Library/Application Support/VoxFlow/models`, `/Library/Application Support/VoxFlow/models`, or repo `models/`).
    public var ncnnModelsDirectory: URL? {
        get {
            let explicit = debugStateBox.withLock { $0.explicitNcnnModelsDirectory }
            return Self.resolveNcnnModelsDirectory(
                explicitDirectory: explicit,
                environment: environmentOverrides
            )
        }
        set {
            debugStateBox.withLock { $0.explicitNcnnModelsDirectory = newValue }
        }
    }

    /// Runtime ASR model override discriminant (`0` = Auto, `1` = CoreML ANE SenseVoiceSmall-INT8, `2` = ncnn SenseVoiceSmall-INT8, `3` = ncnn Streaming Zipformer Bilingual, `4` = Apple On-Device Speech, `5` = ncnn Qwen3-ASR-0.6B-INT8, `6` = ncnn Qwen3-ASR-1.7B-INT8).
    public var asrModelOverrideRaw: UInt32 {
        get { debugStateBox.withLock { $0.asrModelOverrideRaw } }
        set {
            let clamped = newValue <= 6 ? newValue : 0
            debugStateBox.withLock { $0.asrModelOverrideRaw = clamped }
            refreshRuntimeStatusForOverride(clamped)
        }
    }

    /// Runtime Qwen neural polish mode discriminant (`0` = Auto, `1` = Force On, `2` = Off Deterministic, `3` = Bypass Raw).
    public var qwenPolishModeRaw: UInt32 {
        get { debugStateBox.withLock { $0.qwenPolishModeRaw } }
        set {
            let clamped = newValue <= 3 ? newValue : 0
            debugStateBox.withLock { $0.qwenPolishModeRaw = clamped }
        }
    }

    /// Runtime Qwen backend override discriminant (`0` = Auto, `1` = CoreML ANE Qwen3-0.6B-LUT6, `2` = ncnn Qwen3-0.6B-INT8, `3` = CoreML ANE Qwen3-4B-LUT4, `4` = ncnn Qwen3.5-2B-INT8, `5` = ncnn Qwen3.5-4B-INT8).
    public var qwenBackendOverrideRaw: UInt32 {
        get { debugStateBox.withLock { $0.qwenBackendOverrideRaw } }
        set {
            let clamped = newValue <= 5 ? newValue : 0
            debugStateBox.withLock { $0.qwenBackendOverrideRaw = clamped }
        }
    }

    /// Latest per-frame speech probability in `[0.0, 1.0]` evaluated by Stage-0 VAD.
    public var latestVADProbability: Float {
        debugStateBox.withLock { $0.latestVADProbability }
    }

    /// Stage-by-stage backend names, latencies in milliseconds, and optional Qwen SLM rewrite output for the most recent utterance.
    public var lastTranscriptionDiagnostics: (
        asrBackendUsed: String,
        asrLatencyMs: Double,
        polishEngineUsed: String,
        polishLatencyMs: Double,
        qwenOutputText: String?
    ) {
        debugStateBox.withLock { state in
            (
                asrBackendUsed: state.asrBackendUsed,
                asrLatencyMs: state.asrLatencyMs,
                polishEngineUsed: state.polishEngineUsed,
                polishLatencyMs: state.polishLatencyMs,
                qwenOutputText: state.qwenOutputText
            )
        }
    }

    /// Suppresses and purges all in-flight and sealed debug PCM/transcript buffers while a password or secure text field is focused.
    public func setDebugSecureFieldSuppression(_ suppressed: Bool) {
        debugStateBox.withLock { state in
            state.suppressCaptureForSecureField = suppressed
            if suppressed {
                state.inFlightPipelinePCM.removeAll(keepingCapacity: false)
                state.lastSealedPipelinePCM.removeAll(keepingCapacity: false)
                state.lastSealedRawTranscript = ""
                state.qwenOutputText = nil
            }
        }
    }

    /// Clears any sealed debug utterance buffers after cancellation or secure-field rejection.
    public func clearSealedDebugUtterance() {
        debugStateBox.withLock { state in
            state.inFlightPipelinePCM.removeAll(keepingCapacity: false)
            state.lastSealedPipelinePCM.removeAll(keepingCapacity: false)
            state.lastSealedRawTranscript = ""
            state.qwenOutputText = nil
        }
    }

    /// Drains the most recently sealed non-secure utterance's `16 kHz` pipeline PCM, raw ASR transcript, and stage diagnostics.
    public func takeSealedDebugUtterance() -> (
        samples16k: [Float],
        rawTranscript: String,
        asrBackendUsed: String,
        asrLatencyMs: Double,
        polishEngineUsed: String,
        polishLatencyMs: Double,
        qwenOutputText: String?
    )? {
        debugStateBox.withLock { state in
            guard !state.suppressCaptureForSecureField else {
                state.inFlightPipelinePCM.removeAll(keepingCapacity: false)
                state.lastSealedPipelinePCM.removeAll(keepingCapacity: false)
                state.lastSealedRawTranscript = ""
                return nil
            }
            let samples = state.lastSealedPipelinePCM
            let rawText = state.lastSealedRawTranscript
            state.lastSealedPipelinePCM.removeAll(keepingCapacity: false)
            state.lastSealedRawTranscript = ""
            guard !samples.isEmpty || !rawText.isEmpty else {
                return nil
            }
            return (
                samples16k: samples,
                rawTranscript: rawText,
                asrBackendUsed: state.asrBackendUsed,
                asrLatencyMs: state.asrLatencyMs,
                polishEngineUsed: state.polishEngineUsed,
                polishLatencyMs: state.polishLatencyMs,
                qwenOutputText: state.qwenOutputText
            )
        }
    }

    private let explicitModelDirectory: URL?
    private let environmentOverrides: [String: String]
    private let debugStateBox: OSAllocatedUnfairLock<DebugRuntimeState>
    private let debugEvalNcnnLock = NSLock()
    private var debugEvalMultilingualHandle: OpaquePointer?
    private var debugEvalMultilingualDirPath: String?
    private let runtimeStatusBox: OSAllocatedUnfairLock<ANERuntimeStatus>
    private let statusObserverBox = OSAllocatedUnfairLock<(@Sendable (ANERuntimeStatus) -> Void)?>(initialState: nil)
    private let unavailableOnHostBox = OSAllocatedUnfairLock(initialState: false)
    private let warmupPhaseBox = OSAllocatedUnfairLock(initialState: CoreMLWarmupPhase.notStarted)

    private static let pcm16kMonoFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: 16_000.0,
        channels: 1,
        interleaved: false
    )

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "CoreMLANE")
    private let aneLoaderQueue = DispatchQueue(
        label: "com.voxflow.ane.loader",
        qos: .userInitiated
    )
    private let slmLoaderQueue = DispatchQueue(
        label: "com.voxflow.ane.slm-loader",
        qos: .utility
    )
    private struct QwenSLMState: Sendable {
        var engine: CoreMLQwenANEEngine?
        var loading: Bool = false
        var failedRootPath: String?
    }

    private let aneSerialQueue = DispatchQueue(
        label: "com.voxflow.ane.serial",
        qos: .userInteractive
    )
    private let qwenStateBox = OSAllocatedUnfairLock(initialState: [QwenANEModelSpec: QwenSLMState]())
    private let speechCallbackQueue: OperationQueue
    private let speechOverride: SpeechTranscriberOverride?

    private var memoryPressureSource: DispatchSourceMemoryPressure?
    private var vadModel: MLModel?
    private var vadAudioInput4160: MLMultiArray?
    private var vadHiddenState: MLMultiArray?
    private var vadCellState: MLMultiArray?
    private var vadContext64: [Float] = [Float](repeating: 0.0, count: 64)
    private var vadPending4096: [Float] = []
    private var lastCoreMLVADFrameProb: Float = 0.0
    private var hasEvaluatedCoreMLVADWindow: Bool = false
    private var vadCoreMLDisabled: Bool = false
    private var vadLoadProbedOnce: Bool = false
    private var senseVoicePipeline: SenseVoiceCoreMLPipeline?
    private var coremlANEUnavailableOnHost: Bool = false
    private var logitsFP32ScratchRow: [Float] = [Float](repeating: 0.0, count: 25_056)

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
    private var completedPieceTranscripts: [String] = []
    private var trailingSilenceSamples16k: Int = 0
    private var lastSpeechSampleCount: Int = 0
    private var segmentHasSpeechEnergy: Bool = false
    private var latestPartialText: String = ""
    private var adaptiveNoiseFloorDB: Float = -52.0
    private var evictedCountUnderPressure: UInt64 = 0

    /// Returns `true` when CoreML reports an accessible `.neuralEngine` compute device on this host.
    public static var hostHasNeuralEngineComputeDevice: Bool {
        MLModel.availableComputeDevices.contains { device in
            if case .neuralEngine = device {
                return true
            }
            return false
        }
    }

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

    /// Resolves the CoreML ANE bundle directory in strict priority order: `VOXFLOW_COREML_MODELS_DIR` -> explicit `modelDirectory` -> `~/Library/Application Support/VoxFlow/CoreMLModels` -> `/Library/Application Support/VoxFlow/CoreMLModels` -> `Bundle.main.resourceURL/CoreMLModels`.
    public static func resolveCoreMLModelsDirectory(
        explicitDirectory: URL? = nil,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        userApplicationSupportDirectory: URL? = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
        systemApplicationSupportDirectory: URL = URL(fileURLWithPath: "/Library/Application Support", isDirectory: true),
        bundleResourceURL: URL? = Bundle.main.resourceURL
    ) -> URL {
        if let rawEnv = environment["VOXFLOW_COREML_MODELS_DIR"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !rawEnv.isEmpty
        {
            return URL(fileURLWithPath: rawEnv, isDirectory: true)
        }
        if let explicitDirectory {
            return explicitDirectory
        }

        let userCoreMLDir = (userApplicationSupportDirectory
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true))
            .appendingPathComponent("VoxFlow", isDirectory: true)
            .appendingPathComponent("CoreMLModels", isDirectory: true)
        let systemCoreMLDir = systemApplicationSupportDirectory
            .appendingPathComponent("VoxFlow", isDirectory: true)
            .appendingPathComponent("CoreMLModels", isDirectory: true)
        var candidates: [URL] = [userCoreMLDir, systemCoreMLDir]
        if let bundled = bundleResourceURL?.appendingPathComponent("CoreMLModels", isDirectory: true) {
            candidates.append(bundled)
        }

        for candidate in candidates where hasCompleteCoreMLAndQwenBundle(at: candidate) {
            return candidate
        }
        for candidate in candidates where hasCompleteSenseVoiceCoreMLBundle(at: candidate) {
            return candidate
        }
        for candidate in candidates where FileManager.default.fileExists(atPath: candidate.path) {
            return candidate
        }
        return userCoreMLDir
    }

    /// Verifies that `SenseVoiceSmall`, `Silero VAD`, and `Qwen3-0.6B-ANE` CoreML bundles exist and are non-empty.
    public static func hasCompleteCoreMLAndQwenBundle(at directory: URL) -> Bool {
        let fm = FileManager.default
        for rel in requiredCoreMLRelativeFiles {
            let fileURL = directory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Calibrates the 8-subchunk noisy-OR union probability of `silero-vad-unified-256ms-v6.2.1.mlmodelc` (FluidAudio silence `< 0.70`, speech `>= 0.85`) to per-frame speech probability (`< 0.25` when `u < 0.75`, `>= 0.75` when `u >= 0.80`).
    public static func calibrateUnifiedSileroVADProbability(_ rawUnionProbability: Float) -> Float {
        guard rawUnionProbability.isFinite else { return 0.0 }
        let u = min(1.0, max(0.0, rawUnionProbability))
        if u < 0.75 {
            let normalized = u / 0.75
            return 0.24 * normalized * normalized
        }
        if u < 0.80 {
            return 0.24 + ((u - 0.75) / 0.05) * 0.51
        }
        return min(1.0, 0.75 + ((u - 0.80) / 0.20) * 0.25)
    }

    /// Verifies `SenseVoicePreprocessor.mlmodelc`, `SenseVoiceSmall_int8.mlmodelc`, and `vocab.json` for ASR loading.
    public static func hasCompleteSenseVoiceCoreMLBundle(at directory: URL) -> Bool {
        let fm = FileManager.default
        let asrFiles = [
            "SenseVoicePreprocessor.mlmodelc/coremldata.bin",
            "SenseVoicePreprocessor.mlmodelc/model.mil",
            "SenseVoicePreprocessor.mlmodelc/weights/weight.bin",
            "SenseVoiceSmall_int8.mlmodelc/coremldata.bin",
            "SenseVoiceSmall_int8.mlmodelc/model.mil",
            "SenseVoiceSmall_int8.mlmodelc/weights/weight.bin",
            "vocab.json"
        ]
        for rel in asrFiles {
            let fileURL = directory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Inspects `MLComputePlan` for a compiled `.mlmodelc` bundle using `computeUnits` and counts operations whose preferred compute device is `.neuralEngine`.
    public static func inspectANEComputePlan(
        contentsOf compiledModelURL: URL,
        computeUnits: MLComputeUnits
    ) async throws -> (aneOpCount: Int, totalOpCount: Int) {
        let config = MLModelConfiguration()
        config.computeUnits = computeUnits
        return try await inspectANEComputePlan(contentsOf: compiledModelURL, configuration: config)
    }

    /// Purges the current process's `com.apple.e5rt.e5bundlecache` directory under `~/Library/Caches` when Apple's `E5RT` compiler hits a truncated cached `.e5bundle`.
    public static func purgeCurrentProcessE5BundleCache() {
        guard let cachesRoot = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first else {
            return
        }
        let processName = ProcessInfo.processInfo.processName
        let bundleID = Bundle.main.bundleIdentifier
        var candidateDirs: [URL] = [
            cachesRoot.appendingPathComponent("com.apple.e5rt.e5bundlecache", isDirectory: true),
            cachesRoot
                .appendingPathComponent(processName, isDirectory: true)
                .appendingPathComponent("com.apple.e5rt.e5bundlecache", isDirectory: true)
        ]
        if let bundleID, !bundleID.isEmpty {
            candidateDirs.append(
                cachesRoot
                    .appendingPathComponent(bundleID, isDirectory: true)
                    .appendingPathComponent("com.apple.e5rt.e5bundlecache", isDirectory: true)
            )
        }
        for dir in candidateDirs where FileManager.default.fileExists(atPath: dir.path) {
            try? FileManager.default.removeItem(at: dir)
        }
    }

    /// Inspects `MLComputePlan` for a compiled `.mlmodelc` bundle and counts operations whose preferred compute device is `.neuralEngine`.
    public static func inspectANEComputePlan(
        contentsOf compiledModelURL: URL,
        configuration: MLModelConfiguration
    ) async throws -> (aneOpCount: Int, totalOpCount: Int) {
        let computePlan: MLComputePlan
        do {
            computePlan = try await MLComputePlan.load(
                contentsOf: compiledModelURL,
                configuration: configuration
            )
        } catch {
            // CoreML E5RT caches compiled .e5bundle segmentation analytics per process under ~/Library/Caches/<proc>/com.apple.e5rt.e5bundlecache; purge and retry once if a stale entry throws Code=0.
            purgeCurrentProcessE5BundleCache()
            computePlan = try await MLComputePlan.load(
                contentsOf: compiledModelURL,
                configuration: configuration
            )
        }
        let fnName = configuration.functionName ?? "main"
        guard case let .program(program) = computePlan.modelStructure,
              let targetFunction = program.functions[fnName] ?? program.functions["main"] ?? program.functions.values.first
        else {
            return (0, 0)
        }
        var aneOpCount = 0
        var scheduledOpCount = 0
        for op in targetFunction.block.operations {
            guard let usage = computePlan.deviceUsage(for: op) else { continue }
            scheduledOpCount += 1
            if case .neuralEngine = usage.preferred {
                aneOpCount += 1
            }
        }
        let totalOpCount = scheduledOpCount > 0 ? scheduledOpCount : targetFunction.block.operations.count
        return (aneOpCount, totalOpCount)
    }

    /// Verifies that all required base `ncnn` Silero VAD, SenseVoiceSmall-INT8, and Qwen3-0.6B-INT8 files exist and are non-empty.
    public static func hasCompleteNcnnBundle(at directory: URL) -> Bool {
        let fm = FileManager.default
        for rel in requiredNcnnRelativeFiles {
            let fileURL = directory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Verifies that base `ncnn` Silero VAD and SenseVoiceSmall-INT8 ASR files exist and are non-empty.
    public static func hasCompleteNcnnASRBundle(at directory: URL) -> Bool {
        let fm = FileManager.default
        for rel in requiredNcnnRelativeFiles where !rel.hasPrefix("qwen3-0.6b-int8/") {
            let fileURL = directory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Default user-writable `~/Library/Application Support/VoxFlow/models/coreml-ane` root for on-demand CoreML ANE SLM bundles (such as `qwen3-4b-ane`).
    public static func defaultUserDownloadedCoreMLDirectory(
        userApplicationSupportDirectory: URL? = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
    ) -> URL {
        (userApplicationSupportDirectory ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true))
            .appendingPathComponent("VoxFlow", isDirectory: true)
            .appendingPathComponent("models", isDirectory: true)
            .appendingPathComponent("coreml-ane", isDirectory: true)
    }

    /// Verifies that all compiled `.mlmodelc` chunks and BPE files for `CoreML ANE · Qwen3-4B-LUT4` (`qwen3-4b-ane`) exist under `coremlRootDirectory`.
    public static func hasCompleteCoreMLQwen4BBundle(at coremlRootDirectory: URL) -> Bool {
        if #available(macOS 15.0, *) {
            return CoreMLQwenANEEngine.hasCompleteBundle(at: coremlRootDirectory, spec: .qwen3_4b)
        }
        return false
    }

    /// Verifies that `silero-vad` and all `ncnn` audio-LLM weights for `subdir` (`qwen3-asr-0.6b-int8` or `qwen3-asr-1.7b-int8`) exist and are non-empty under `modelsDirectory`.
    public static func hasCompleteQwen3AsrBundle(
        at modelsDirectory: URL,
        subdir: String
    ) -> Bool {
        guard !subdir.isEmpty else { return false }
        let requiredFiles = [
            "silero-vad/silero.ncnn.param",
            "silero-vad/silero.ncnn.bin",
            "\(subdir)/model.json",
            "\(subdir)/vocab.txt",
            "\(subdir)/merges.txt",
            "\(subdir)/qwen3_asr_mel.ncnn.param",
            "\(subdir)/qwen3_asr_mel.ncnn.bin",
            "\(subdir)/qwen3_asr_audio_conv.ncnn.param",
            "\(subdir)/qwen3_asr_audio_conv.ncnn.bin",
            "\(subdir)/qwen3_asr_audio_encoder.ncnn.param",
            "\(subdir)/qwen3_asr_audio_encoder.ncnn.bin",
            "\(subdir)/qwen3_asr_text_embed.ncnn.param",
            "\(subdir)/qwen3_asr_text_embed.ncnn.bin",
            "\(subdir)/qwen3_asr_decoder.ncnn.param",
            "\(subdir)/qwen3_asr_decoder.ncnn.bin",
            "\(subdir)/qwen3_asr_lm_head.ncnn.param"
        ]
        let fm = FileManager.default
        for rel in requiredFiles {
            let fileURL = modelsDirectory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Verifies that all `ncnn` text SLM weights and BPE files for `subdir` (`qwen3-0.6b-int8`, `qwen3.5-2b-int8`, or `qwen3.5-4b-int8`) exist and are non-empty under `modelsDirectory`.
    public static func hasCompleteNcnnSlmBundle(
        at modelsDirectory: URL,
        subdir: String
    ) -> Bool {
        guard !subdir.isEmpty else { return false }
        let prefix: String
        switch subdir {
        case "qwen3-0.6b-int8":
            prefix = "qwen3"
        case "qwen3.5-2b-int8":
            prefix = "qwen3.5_2b"
        case "qwen3.5-4b-int8":
            prefix = "qwen3.5_4b"
        default:
            prefix = subdir
                .replacingOccurrences(of: "-int8", with: "")
                .replacingOccurrences(of: "-", with: "_")
        }
        let requiredFiles = [
            "\(subdir)/model.json",
            "\(subdir)/vocab.txt",
            "\(subdir)/merges.txt",
            "\(subdir)/\(prefix)_embed_token.ncnn.param",
            "\(subdir)/\(prefix)_embed_token.ncnn.bin",
            "\(subdir)/\(prefix)_decoder.ncnn.param",
            "\(subdir)/\(prefix)_decoder.ncnn.bin",
            "\(subdir)/\(prefix)_proj_out.ncnn.param"
        ]
        let fm = FileManager.default
        for rel in requiredFiles {
            let fileURL = modelsDirectory.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Auto-resolves the local `ncnn` model bundle across `VOXFLOW_MODELS_DIR`, `~/Library/Application Support/VoxFlow/models`, `/Library/Application Support/VoxFlow/models`, app bundle resources, and repository `models/`.
    public static func resolveNcnnModelsDirectory(
        explicitDirectory: URL? = nil,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        userApplicationSupportDirectory: URL? = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
        systemApplicationSupportDirectory: URL = URL(fileURLWithPath: "/Library/Application Support", isDirectory: true),
        bundleResourceURL: URL? = Bundle.main.resourceURL
    ) -> URL? {
        if let explicitDirectory {
            return explicitDirectory
        }
        if let rawEnv = environment["VOXFLOW_MODELS_DIR"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !rawEnv.isEmpty
        {
            return URL(fileURLWithPath: rawEnv, isDirectory: true)
        }

        var candidates: [URL] = []
        if let userSupport = userApplicationSupportDirectory {
            candidates.append(
                userSupport
                    .appendingPathComponent("VoxFlow", isDirectory: true)
                    .appendingPathComponent("models", isDirectory: true)
            )
        }
        candidates.append(
            systemApplicationSupportDirectory
                .appendingPathComponent("VoxFlow", isDirectory: true)
                .appendingPathComponent("models", isDirectory: true)
        )
        if let bundled = bundleResourceURL?.appendingPathComponent("models", isDirectory: true) {
            candidates.append(bundled)
        }
        candidates.append(
            URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
                .appendingPathComponent("models", isDirectory: true)
        )

        var walkDir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            candidates.append(walkDir.appendingPathComponent("models", isDirectory: true))
            let dotGit = walkDir.appendingPathComponent(".git", isDirectory: false)
            if let gitPointer = try? String(contentsOf: dotGit, encoding: .utf8),
               let prefixRange = gitPointer.range(of: "gitdir:")
            {
                let rawGitDir = gitPointer[prefixRange.upperBound...]
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedGitURL = URL(fileURLWithPath: rawGitDir, relativeTo: walkDir).standardizedFileURL
                let mainRepoRoot = resolvedGitURL
                    .deletingLastPathComponent()
                    .deletingLastPathComponent()
                    .deletingLastPathComponent()
                candidates.append(mainRepoRoot.appendingPathComponent("models", isDirectory: true))
            }
            let parent = walkDir.deletingLastPathComponent()
            if parent.path == walkDir.path {
                break
            }
            walkDir = parent
        }

        for candidate in candidates where hasCompleteNcnnBundle(at: candidate) {
            return candidate
        }
        for candidate in candidates where hasCompleteNcnnASRBundle(at: candidate) {
            return candidate
        }
        for candidate in candidates where
            hasCompleteQwen3AsrBundle(at: candidate, subdir: "qwen3-asr-0.6b-int8")
            || hasCompleteQwen3AsrBundle(at: candidate, subdir: "qwen3-asr-1.7b-int8")
            || hasCompleteNcnnSlmBundle(at: candidate, subdir: "qwen3.5-2b-int8")
            || hasCompleteNcnnSlmBundle(at: candidate, subdir: "qwen3.5-4b-int8")
            || hasCompleteNcnnSlmBundle(at: candidate, subdir: "qwen3-0.6b-int8")
        {
            return candidate
        }
        return nil
    }

    public init(
        hardwareProfile: ANEHardwareProfile = .probeCurrentHost(),
        modelDirectory: URL? = nil,
        ncnnModelsDirectory: URL? = nil,
        speechOverride: SpeechTranscriberOverride? = nil,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) {
        self.hardwareProfile = hardwareProfile
        self.explicitModelDirectory = modelDirectory
        self.debugStateBox = OSAllocatedUnfairLock(
            initialState: DebugRuntimeState(explicitNcnnModelsDirectory: ncnnModelsDirectory)
        )
        self.speechOverride = speechOverride
        self.environmentOverrides = environment

        let cbQueue = OperationQueue()
        cbQueue.name = "com.voxflow.ane.speech.callbacks"
        cbQueue.maxConcurrentOperationCount = 1
        cbQueue.qualityOfService = .userInteractive
        self.speechCallbackQueue = cbQueue

        self.modelDirectory = Self.resolveCoreMLModelsDirectory(
            explicitDirectory: modelDirectory,
            environment: environment
        )
        #if arch(arm64)
        let initialBackend: ANEBackendKind = (speechOverride == nil && Self.hostHasNeuralEngineComputeDevice)
            ? .warmingUpCoreMLANE
            : .ncnnSIMD
        #else
        let initialBackend: ANEBackendKind = .ncnnSIMD
        #endif
        self.runtimeStatusBox = OSAllocatedUnfairLock(
            initialState: ANERuntimeStatus(
                backendKind: initialBackend,
                chipGeneration: hardwareProfile.chipGeneration
            )
        )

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
        if let evalHandle = debugEvalMultilingualHandle {
            vf_multilingual_asr_destroy(evalHandle)
        }
        memoryPressureSource?.cancel()
    }

    /// Current truthful runtime backend status without blocking `@MainActor` on `aneSerialQueue`.
    public var runtimeStatus: ANERuntimeStatus {
        runtimeStatusBox.withLock { $0 }
    }

    /// Observer invoked whenever `runtimeStatus` transitions during warmup, lazy load, or `NaN` fallback.
    public var onRuntimeStatusChange: (@Sendable (ANERuntimeStatus) -> Void)? {
        get { statusObserverBox.withLock { $0 } }
        set { statusObserverBox.withLock { $0 = newValue } }
    }

    /// True iff `SenseVoiceSmall_int8.mlmodelc` is actively verified and running on the Apple Neural Engine.
    public var isCoreMLANEActive: Bool {
        runtimeStatus.isCoreMLANEActive
    }

    /// True when FP16 `NaN` was observed on this host, forcing `ncnn` fallback.
    public var isCoreMLANEUnavailableOnHost: Bool {
        unavailableOnHostBox.withLock { $0 }
    }

    /// Transitions cold startup state to `.warmingUp` before trigger monitoring begins so `sessionQueue` never blocks on `aned` compilation.
    public func markWarmupInProgressIfNeeded() {
        guard speechOverride == nil, !isCoreMLANEUnavailableOnHost else { return }
        let enteredWarmup = warmupPhaseBox.withLock { phase -> Bool in
            guard phase == .notStarted else { return false }
            phase = .warmingUp
            return true
        }
        #if arch(arm64)
        if enteredWarmup && Self.hostHasNeuralEngineComputeDevice {
            publishRuntimeStatusLocked(.warmingUpCoreMLANE)
        }
        #else
        _ = enteredWarmup
        #endif
    }

    internal func enqueueLoaderBlockForTesting(_ work: @escaping @Sendable () -> Void) {
        aneLoaderQueue.async(execute: work)
    }

    /// True when local multilingual SenseVoice ASR is loaded via either CoreML ANE or `ncnn` SIMD.
    public var isMultilingualASRActive: Bool {
        if speechOverride == nil && warmupPhaseBox.withLock({ $0 == .notStarted }) {
            aneLoaderQueue.sync {
                executeBackgroundLoadOnLoaderQueue()
            }
        }
        return aneSerialQueue.sync {
            if senseVoicePipeline != nil {
                return true
            }
            return ensureMultilingualASRLocked() != nil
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

    /// Compiles and pre-warms CoreML ANE `.mlmodelc` bundles on `aneLoaderQueue` without holding `aneSerialQueue`, verifying real ANE execution via a finite bucket-128 prediction.
    public func warmupModels() async {
        markWarmupInProgressIfNeeded()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            aneLoaderQueue.async { [weak self] in
                self?.executeBackgroundLoadOnLoaderQueue()
                continuation.resume()
            }
        }
    }

    /// Synchronously forces clean-page CoreML and `IOSurface` eviction (invoked automatically under OS RAM pressure).
    public func evictCleanModelPagesForMemoryPressure() {
        aneLoaderQueue.sync {
            aneSerialQueue.sync {
                releaseLoadedResourcesLocked(reason: "manual_or_test_pressure")
            }
        }
    }

    /// Returns the number of times OS memory pressure triggered clean-page model release.
    public var memoryPressureEvictionCount: UInt64 {
        aneSerialQueue.sync { evictedCountUnderPressure }
    }

    /// Stage 0 Silero VAD callback (`VfVadProbFn`): evaluates a 32 ms (`512`-sample @ 16 kHz) frame using stateful `silero-vad-unified-256ms-v6.2.1.mlmodelc`, instant spectral VAD while warming up, or `ncnn` fallback.
    public func evaluateVADProbability(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> Float {
        guard let base = pcm.baseAddress, !pcm.isEmpty else {
            debugStateBox.withLock { $0.latestVADProbability = 0.0 }
            return 0.0
        }
        let evaluated: Float = aneSerialQueue.sync {
            var meanSquare: Float = 0.0
            vDSP_measqv(base, 1, &meanSquare, vDSP_Length(pcm.count))
            let frameRMS = sqrtf(max(0.0, meanSquare))
            let isBelowSilenceGate = frameRMS < Self.sileroVADSilenceRMSGate

            if speechOverride != nil {
                if isBelowSilenceGate {
                    return 0.0
                }
                return computeSpectralEnergyVADLocked(pcm: pcm, sampleRateHz: sampleRateHz)
            }

            let isWarmingUp = warmupPhaseBox.withLock { $0 == .warmingUp }

            if vadModel == nil && !vadCoreMLDisabled && !vadLoadProbedOnce && !isWarmingUp {
                tryLoadVADLocked()
            }

            if let model = vadModel {
                let samples16k = resampleTo16kHzIfNeeded(pcm: pcm, sampleRateHz: sampleRateHz)
                if !samples16k.isEmpty,
                   let prob = runCoreMLVADLocked(
                       model: model,
                       samples16k: samples16k,
                       rawPCM: pcm,
                       sampleRateHz: sampleRateHz,
                       isBelowSilenceGate: isBelowSilenceGate
                   )
                {
                    return min(1.0, max(0.0, prob))
                }
            }

            if isWarmingUp && vadModel == nil {
                let samples16k = resampleTo16kHzIfNeeded(pcm: pcm, sampleRateHz: sampleRateHz)
                if !samples16k.isEmpty {
                    appendPendingSamplesDuringWarmupLocked(samples16k)
                }
                if isBelowSilenceGate {
                    return 0.0
                }
                return computeSpectralEnergyVADLocked(pcm: pcm, sampleRateHz: sampleRateHz)
            }

            if senseVoicePipeline == nil,
               let handle = multilingualASRHandle ?? ensureMultilingualASRLocked()
            {
                var prob: Float = 0.0
                let rc = vf_multilingual_asr_vad_prob(
                    handle,
                    base,
                    pcm.count,
                    sampleRateHz,
                    &prob
                )
                if isBelowSilenceGate {
                    return 0.0
                }
                if rc == Int32(VF_OK.rawValue) {
                    return min(1.0, max(0.0, prob))
                }
            }
            if isBelowSilenceGate {
                return 0.0
            }
            return computeSpectralEnergyVADLocked(pcm: pcm, sampleRateHz: sampleRateHz)
        }
        let clamped = min(1.0, max(0.0, evaluated.isFinite ? evaluated : 0.0))
        debugStateBox.withLock { $0.latestVADProbability = clamped }
        return clamped
    }

    /// Resets streaming state, stateful 256ms Silero VAD LSTM state, active `SFSpeechAudioBufferRecognitionRequest`, and utterance PCM accumulator (`VfStreamResetFn`).
    public func resetStream() {
        debugStateBox.withLock { state in
            state.inFlightPipelinePCM.removeAll(keepingCapacity: true)
            state.latestVADProbability = 0.0
        }
        aneSerialQueue.sync {
            activeSpeechSession?.cancel()
            activeSpeechSession = nil
            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            pendingStreamingPCM.removeAll(keepingCapacity: true)
            completedPieceTranscripts.removeAll(keepingCapacity: true)
            trailingSilenceSamples16k = 0
            lastSpeechSampleCount = 0
            segmentHasSpeechEnergy = false
            latestPartialText = ""
            adaptiveNoiseFloorDB = min(adaptiveNoiseFloorDB, -48.0)
            resetStatefulVADLocked()
            speechOverride?.onReset()
            if let handle = multilingualASRHandle {
                _ = vf_multilingual_asr_reset(handle)
            }
            if #available(macOS 15.0, *), let store = stateStoreBox as? StatefulANESnapshotStore,
               let model = streamingASRModels[.ms160]
            {
                store.streamingState = model.makeState()
            }
        }
    }

    /// Audio ingestion callback (`VfStreamPushPcmFn`): accumulates non-streaming `16 kHz` audio and finalizes `>= 14 s` pause-delimited pieces on CoreML ANE or `ncnn` (`""` live partial), while forwarding partials only when optional `StreamingZipformer` or On-Device `SFSpeechRecognizer` is selected.
    public func pushStreamingPCM(pcm: UnsafeBufferPointer<Float>, sampleRateHz: UInt32) -> String {
        guard !pcm.isEmpty else { return "" }
        let asrOverride = debugStateBox.withLock { $0.asrModelOverrideRaw }
        if speechOverride == nil && (asrOverride == 0 || asrOverride == 1) && warmupPhaseBox.withLock({ $0 == .notStarted }) {
            aneLoaderQueue.async { [weak self] in
                self?.executeBackgroundLoadOnLoaderQueue()
            }
        }
        return aneSerialQueue.sync {
            let normalized = resampleTo16kHzIfNeeded(pcm: pcm, sampleRateHz: sampleRateHz)
            appendDebugInFlightSamples(normalized)

            if let override = speechOverride {
                let partial = override.onPushPCM(normalized)
                if !partial.isEmpty {
                    latestPartialText = partial
                }
                return latestPartialText
            }

            if asrOverride == 2 || asrOverride == 3 || asrOverride == 5 || asrOverride == 6 {
                if let handle = ensureMultilingualASRLocked(forceNcnn: true) {
                    let setRc = vf_multilingual_asr_set_model_choice(handle, asrOverride)
                    if setRc != Int32(VF_OK.rawValue) {
                        vf_clear_last_error()
                    }
                    publishRuntimeStatusLocked(.ncnnSIMD)
                    if setRc == Int32(VF_OK.rawValue) {
                        let partial = pushToMultilingualASRLocked(
                            handle: handle,
                            pcm: pcm,
                            sampleRateHz: sampleRateHz
                        )
                        if !partial.isEmpty {
                            latestPartialText = partial
                        }
                    } else {
                        accumulatedSegmentPCM.append(contentsOf: normalized)
                    }
                    return latestPartialText
                }
                accumulatedSegmentPCM.append(contentsOf: normalized)
                return latestPartialText
            }

            if asrOverride == 4 {
                accumulatedSegmentPCM.append(contentsOf: normalized)
                if SFSpeechRecognizer.authorizationStatus() == .authorized {
                    publishRuntimeStatusLocked(.speechFrameworkFallback)
                }
                return pushToOnDeviceSpeechFrameworkLocked(samples16k: normalized)
            }

            if asrOverride == 1 && senseVoicePipeline == nil && !coremlANEUnavailableOnHost && warmupPhaseBox.withLock({ $0 != .warmingUp }) {
                tryLoadSenseVoicePipelineOnDemandLocked()
            }

            if senseVoicePipeline == nil && warmupPhaseBox.withLock({ $0 == .warmingUp }) {
                accumulatedSegmentPCM.append(contentsOf: normalized)
                if let handle = multilingualASRHandle ?? ensureMultilingualASRLocked() {
                    _ = vf_multilingual_asr_set_model_choice(handle, 0)
                    let partial = pushToMultilingualASRLocked(
                        handle: handle,
                        pcm: pcm,
                        sampleRateHz: sampleRateHz
                    )
                    if !partial.isEmpty {
                        latestPartialText = partial
                    }
                }
                return latestPartialText
            }

            if let pipeline = senseVoicePipeline {
                publishRuntimeStatusLocked(.coremlANE)
                let chunkHasSpeech = Self.samplesHaveSpeechEnergy(normalized)
                if !segmentHasSpeechEnergy && !chunkHasSpeech {
                    accumulatedSegmentPCM.append(contentsOf: normalized)
                    if accumulatedSegmentPCM.count > Self.senseVoiceStreamingMinStepSamples {
                        let dropCount = accumulatedSegmentPCM.count - Self.senseVoiceStreamingMinStepSamples
                        accumulatedSegmentPCM.removeFirst(dropCount)
                    }
                    trailingSilenceSamples16k = 0
                    lastSpeechSampleCount = 0
                    return ""
                }

                accumulatedSegmentPCM.append(contentsOf: normalized)
                if chunkHasSpeech {
                    segmentHasSpeechEnergy = true
                    trailingSilenceSamples16k = 0
                    lastSpeechSampleCount = accumulatedSegmentPCM.count
                } else {
                    trailingSilenceSamples16k += normalized.count
                }

                let reachedNaturalPauseCut = accumulatedSegmentPCM.count >= Self.nonStreamingNaturalCutSamples16k
                    && trailingSilenceSamples16k >= Self.nonStreamingPauseCutSamples16k
                let reachedHardCeiling = accumulatedSegmentPCM.count >= Self.nonStreamingHardMaxSamples16k

                guard reachedNaturalPauseCut || reachedHardCeiling else {
                    return ""
                }

                let pieceSamples: [Float]
                if reachedNaturalPauseCut {
                    pieceSamples = accumulatedSegmentPCM
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    segmentHasSpeechEnergy = false
                    trailingSilenceSamples16k = 0
                    lastSpeechSampleCount = 0
                } else {
                    let splitIndex = Self.findQuietestValleySplitIndex(in: accumulatedSegmentPCM)
                    pieceSamples = Array(accumulatedSegmentPCM[0..<splitIndex])
                    accumulatedSegmentPCM.removeFirst(splitIndex)
                    segmentHasSpeechEnergy = Self.samplesHaveSpeechEnergy(accumulatedSegmentPCM)
                    trailingSilenceSamples16k = segmentHasSpeechEnergy ? 0 : accumulatedSegmentPCM.count
                    lastSpeechSampleCount = segmentHasSpeechEnergy ? accumulatedSegmentPCM.count : 0
                }

                switch transcribeSenseVoiceCoreMLUtteranceLocked(pipeline: pipeline, samples: pieceSamples) {
                case .decoded(let pieceText):
                    let trimmed = pieceText.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !trimmed.isEmpty {
                        completedPieceTranscripts.append(trimmed)
                    }
                    return ""
                case .nanDetected:
                    markCoreMLANEUnavailableLocked(reason: "SenseVoiceSmall_int8 piece logits produced NaN")
                    let combinedFallback = pieceSamples + accumulatedSegmentPCM
                    accumulatedSegmentPCM = combinedFallback
                    if let handle = ensureMultilingualASRLocked(forceNcnn: true) {
                        replayAccumulatedPCMToMultilingualASRLocked(handle: handle)
                    }
                    return ""
                case .failed:
                    return ""
                }
            }

            if !hasLegacyCustomCoreMLASRLocked() {
                if let handle = ensureMultilingualASRLocked(forceNcnn: asrOverride == 1) {
                    _ = vf_multilingual_asr_set_model_choice(handle, 0)
                    publishRuntimeStatusLocked(.ncnnSIMD)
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
                accumulatedSegmentPCM.append(contentsOf: normalized)
                if SFSpeechRecognizer.authorizationStatus() == .authorized {
                    publishRuntimeStatusLocked(.speechFrameworkFallback)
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

    /// Path B Final Utterance ASR callback (`VfFinalTranscribeFn`): runs CoreML ANE `SenseVoiceSmall_int8.mlmodelc`, `ncnn` (`SenseVoiceSmall`, `StreamingZipformer`, or `Qwen3-ASR`), or On-Device `SFSpeechRecognizer`.
    public func transcribeFinalUtterance() -> String {
        let startNs = DispatchTime.now().uptimeNanoseconds
        let asrOverride = debugStateBox.withLock { $0.asrModelOverrideRaw }
        if speechOverride == nil && (asrOverride == 0 || asrOverride == 1) {
            let phase = warmupPhaseBox.withLock { $0 }
            if phase == .notStarted {
                aneLoaderQueue.sync {
                    executeBackgroundLoadOnLoaderQueue()
                }
            }
        }
        let outcome: (text: String, backend: String) = aneSerialQueue.sync {
            defer {
                pendingStreamingPCM.removeAll(keepingCapacity: true)
                completedPieceTranscripts.removeAll(keepingCapacity: true)
                trailingSilenceSamples16k = 0
                lastSpeechSampleCount = 0
                segmentHasSpeechEnergy = false
                latestPartialText = ""
            }
            if let override = speechOverride {
                accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                let recognized = override.onFinalizeUtterance().trimmingCharacters(in: .whitespacesAndNewlines)
                let resolved = recognized.isEmpty ? latestPartialText : recognized
                latestPartialText = resolved
                return (resolved, Self.asrBackendLabel(forOverrideRaw: asrOverride, isMockOverride: true))
            }

            if asrOverride == 2 || asrOverride == 3 || asrOverride == 5 || asrOverride == 6 {
                if let handle = multilingualASRHandle ?? ensureMultilingualASRLocked(forceNcnn: true) {
                    let setRc = vf_multilingual_asr_set_model_choice(handle, asrOverride)
                    if setRc != Int32(VF_OK.rawValue) {
                        vf_clear_last_error()
                        if asrOverride == 5 || asrOverride == 6 {
                            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                            return ("", "\(Self.ncnnASRBackendLabel(forChoiceRaw: asrOverride)) Not Installed")
                        }
                    }
                    publishRuntimeStatusLocked(.ncnnSIMD)
                    if !accumulatedSegmentPCM.isEmpty {
                        let bufferedCopy = accumulatedSegmentPCM
                        accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                        bufferedCopy.withUnsafeBufferPointer { buf in
                            let partial = pushToMultilingualASRLocked(handle: handle, pcm: buf, sampleRateHz: 16_000)
                            if !partial.isEmpty {
                                latestPartialText = partial
                            }
                        }
                    }
                    let resolved = finalizeNcnnHandleForChoiceLocked(
                        handle: handle,
                        choiceRaw: asrOverride,
                        fallbackPartial: latestPartialText
                    )
                    latestPartialText = resolved
                    return (resolved, Self.ncnnASRBackendLabel(forChoiceRaw: asrOverride))
                }
                if asrOverride == 5 || asrOverride == 6 {
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    return ("", "\(Self.ncnnASRBackendLabel(forChoiceRaw: asrOverride)) Not Installed")
                }
            }

            if asrOverride == 4 {
                if let resolved = finalizeViaAppleSpeechLocked() {
                    return (resolved, "Apple On-Device Speech")
                }
            }

            if asrOverride == 1 && senseVoicePipeline == nil && !coremlANEUnavailableOnHost && warmupPhaseBox.withLock({ $0 != .warmingUp }) {
                tryLoadSenseVoicePipelineOnDemandLocked()
            }

            if let pipeline = senseVoicePipeline {
                guard segmentHasSpeechEnergy && !accumulatedSegmentPCM.isEmpty else {
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    let mergedPieces = Self.joinTranscriptChunks(completedPieceTranscripts)
                    let resolved = mergedPieces.isEmpty ? latestPartialText : mergedPieces
                    publishRuntimeStatusLocked(.coremlANE)
                    return (resolved, "CoreML ANE · SenseVoiceSmall-INT8")
                }
                switch transcribeSenseVoiceCoreMLUtteranceLocked(
                    pipeline: pipeline,
                    samples: accumulatedSegmentPCM
                ) {
                case .decoded(let transcript):
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    let trimmedTail = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !trimmedTail.isEmpty {
                        completedPieceTranscripts.append(trimmedTail)
                    }
                    let merged = Self.joinTranscriptChunks(completedPieceTranscripts)
                    let resolved = merged.isEmpty ? latestPartialText : merged
                    latestPartialText = resolved
                    publishRuntimeStatusLocked(.coremlANE)
                    logger.debug("CoreML ANE SenseVoiceSmall utterance completed (transcript=\(resolved, privacy: .private))")
                    return (resolved, "CoreML ANE · SenseVoiceSmall-INT8")
                case .nanDetected:
                    markCoreMLANEUnavailableLocked(reason: "SenseVoiceSmall_int8 final logits produced NaN")
                    let capturedCopy = accumulatedSegmentPCM
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    if let handle = ensureMultilingualASRLocked(forceNcnn: true) {
                        _ = vf_multilingual_asr_set_model_choice(handle, 0)
                        _ = vf_multilingual_asr_reset(handle)
                        capturedCopy.withUnsafeBufferPointer { buf in
                            _ = pushToMultilingualASRLocked(handle: handle, pcm: buf, sampleRateHz: 16_000)
                        }
                        let rescued = finalizeMultilingualASRLocked(handle: handle)
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                        if !rescued.isEmpty {
                            completedPieceTranscripts.append(rescued)
                        }
                        let merged = Self.joinTranscriptChunks(completedPieceTranscripts)
                        let resolved = merged.isEmpty ? latestPartialText : merged
                        latestPartialText = resolved
                        return (resolved, "ncnn · SenseVoiceSmall-INT8 (ANE Fallback)")
                    }
                    return (Self.joinTranscriptChunks(completedPieceTranscripts), "CoreML ANE Fallback")
                case .failed:
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    let merged = Self.joinTranscriptChunks(completedPieceTranscripts)
                    return (merged.isEmpty ? latestPartialText : merged, "CoreML ANE · SenseVoiceSmall-INT8")
                }
            }

            if !hasLegacyCustomCoreMLASRLocked(),
               let handle = multilingualASRHandle ?? ensureMultilingualASRLocked(forceNcnn: asrOverride == 1)
            {
                _ = vf_multilingual_asr_set_model_choice(handle, 0)
                publishRuntimeStatusLocked(.ncnnSIMD)
                if !accumulatedSegmentPCM.isEmpty {
                    let bufferedCopy = accumulatedSegmentPCM
                    accumulatedSegmentPCM.removeAll(keepingCapacity: true)
                    bufferedCopy.withUnsafeBufferPointer { buf in
                        _ = pushToMultilingualASRLocked(handle: handle, pcm: buf, sampleRateHz: 16_000)
                    }
                }
                let recognized = finalizeMultilingualASRLocked(handle: handle)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolved = recognized.isEmpty ? latestPartialText : recognized
                latestPartialText = resolved
                logger.debug("Local ncnn SenseVoiceSmall utterance completed (transcript=\(resolved, privacy: .private))")
                let label = (asrOverride == 1)
                    ? "ncnn · SenseVoiceSmall-INT8 (CoreML Unavailable)"
                    : "ncnn · SenseVoiceSmall-INT8"
                return (resolved, label)
            }

            if let resolved = finalizeViaAppleSpeechLocked() {
                return (resolved, "Apple On-Device Speech")
            }

            guard !accumulatedSegmentPCM.isEmpty else {
                return (latestPartialText, "Idle")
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
            let merged = Self.joinTranscriptChunks(results)
            let resolved = merged.isEmpty ? latestPartialText : merged
            logger.debug("Final custom CoreML utterance completed (transcript=\(resolved, privacy: .private))")
            return (resolved, "CoreML ANE Custom Bucket")
        }

        let elapsedMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
        sealDebugInFlightUtterance(
            rawTranscript: outcome.text,
            asrBackendUsed: outcome.backend,
            asrLatencyMs: elapsedMs
        )
        return outcome.text
    }

    /// Stage 2 Neural Polish ANE callback (`VfNeuralPolishFn`): honors `qwenPolishModeRaw` (`0..=3`) and `qwenBackendOverrideRaw` (`0..=5`) across CoreML ANE (`Qwen3-4B-LUT4`, `Qwen3-0.6B-LUT6`), `ncnn` (`Qwen3-0.6B-INT8`, `Qwen3.5-2B-INT8`, `Qwen3.5-4B-INT8`), deterministic `FastPolishEngine`, and raw bypass.
    public func polishTranscript(
        rawText: String,
        profileTag: UInt32,
        selectedText: String,
        isSecureField: Bool
    ) -> String {
        let startNs = DispatchTime.now().uptimeNanoseconds
        if isSecureField {
            setDebugSecureFieldSuppression(true)
            recordPolishDiagnostics(
                engine: "Password Shield Bypass",
                latencyMs: 0.0,
                qwenOutput: nil
            )
            return ""
        }

        let trimmedRaw = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRaw.isEmpty else {
            recordPolishDiagnostics(engine: "Empty Transcript", latencyMs: 0.0, qwenOutput: nil)
            return ""
        }

        let (qwenMode, rawQwenBackend) = debugStateBox.withLock {
            ($0.qwenPolishModeRaw, $0.qwenBackendOverrideRaw)
        }
        let qwenBackend = rawQwenBackend <= 5 ? rawQwenBackend : 0

        if qwenMode == 2 {
            let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            recordPolishDiagnostics(
                engine: "Tier-1 Deterministic FastPolish (Qwen Off)",
                latencyMs: ms,
                qwenOutput: nil
            )
            return ""
        }
        if qwenMode == 3 {
            let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            recordPolishDiagnostics(
                engine: "Bypass Raw (0 Polish)",
                latencyMs: ms,
                qwenOutput: nil
            )
            return ""
        }

        let profile = ANEPolishProfile(rawValue: profileTag) ?? .proseDocument
        let shouldRunSLM: Bool
        if qwenMode == 1 {
            shouldRunSLM = true
        } else {
            shouldRunSLM = Array(trimmedRaw.utf8).withUnsafeBufferPointer { buf -> Bool in
                guard let base = buf.baseAddress else { return false }
                return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                    vf_should_invoke_slm_polish(ptr, buf.count, profileTag, isSecureField)
                }
            }
        }

        if qwenBackend == 2 || qwenBackend == 4 || qwenBackend == 5 {
            guard shouldRunSLM else {
                let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
                recordPolishDiagnostics(
                    engine: "Tier-1 Deterministic FastPolish (Auto Router)",
                    latencyMs: ms,
                    qwenOutput: nil
                )
                return ""
            }
            let effectiveModeTag: UInt32 = (qwenMode == 1) ? 1 : 0
            if let preview = Self.invokeNcnnPolishPreviewFFI(
                modelsDirectory: ncnnModelsDirectory,
                rawText: trimmedRaw,
                profileTag: profileTag,
                selectedText: selectedText,
                qwenModeTag: effectiveModeTag,
                qwenBackendTag: qwenBackend
            ),
            !preview.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            {
                let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
                let usedSLM = (preview.tierRaw == 3)
                recordPolishDiagnostics(
                    engine: usedSLM ? Self.ncnnSLMBackendLabel(forBackendRaw: qwenBackend) : "ncnn · Tier-1 FastPolish",
                    latencyMs: ms,
                    qwenOutput: usedSLM ? preview.text : nil
                )
                return preview.text
            }
            let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            recordPolishDiagnostics(
                engine: "Tier-1 Deterministic FastPolish (ncnn Fallback)",
                latencyMs: ms,
                qwenOutput: nil
            )
            return ""
        }

        #if arch(arm64)
        let allowCoreMLQwenInTests = (speechOverride == nil) || (explicitModelDirectory != nil)
        if #available(macOS 15.0, *),
           shouldRunSLM,
           allowCoreMLQwenInTests,
           hardwareProfile.supportsTier3SpeculativeSLM,
           Self.hostHasNeuralEngineComputeDevice
        {
            let shouldBlockLoad = (profile == .selectedTextCommand)
                || (qwenMode == 1)
                || (qwenBackend == 1)
                || (qwenBackend == 3)
            let candidateSpecs = preferredCoreMLQwenSpecs(forBackendRaw: qwenBackend)
            for spec in candidateSpecs {
                if let qwenEngine = resolveOrLoadQwenANEEngine(
                    spec: spec,
                    blockingForSelectionCommand: shouldBlockLoad
                ) {
                    let (maxTokens, budgetMs) = Self.coreMLQwenLimits(
                        for: spec,
                        profile: profile,
                        isDebugEvaluation: false
                    )
                    if let result = try? qwenEngine.rewrite(
                        rawText: trimmedRaw,
                        profile: profile,
                        selectedText: selectedText,
                        maxNewTokens: maxTokens,
                        budgetMillis: budgetMs
                    ),
                    !result.text.isEmpty
                    {
                        let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
                        recordPolishDiagnostics(
                            engine: spec.displayName,
                            latencyMs: ms,
                            qwenOutput: result.text
                        )
                        return result.text
                    }
                }
            }
        }
        #endif
        guard shouldRunSLM else {
            let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            recordPolishDiagnostics(
                engine: "Tier-1 Deterministic FastPolish (Auto Router)",
                latencyMs: ms,
                qwenOutput: nil
            )
            return ""
        }

        if qwenBackend == 0,
           speechOverride == nil,
           let preview = Self.invokeNcnnPolishPreviewFFI(
               modelsDirectory: ncnnModelsDirectory,
               rawText: trimmedRaw,
               profileTag: profileTag,
               selectedText: selectedText,
               qwenModeTag: (qwenMode == 1) ? 1 : 0,
               qwenBackendTag: 0
           ),
           !preview.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        {
            let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            let usedSLM = (preview.tierRaw == 3)
            recordPolishDiagnostics(
                engine: usedSLM ? Self.ncnnSLMBackendLabel(forBackendRaw: 0, modelsDirectory: ncnnModelsDirectory) : "ncnn · Tier-1 FastPolish",
                latencyMs: ms,
                qwenOutput: usedSLM ? preview.text : nil
            )
            return preview.text
        }

        let fallbackOut: (text: String, engine: String) = aneSerialQueue.sync {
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
                    return (rewritten, "CoreML ANE · Speculative SLM")
                }
            }

            if editTaggerModels[bucket] == nil {
                tryLoadEditTaggerBucketLocked(bucket)
            }
            if let tagger = editTaggerModels[bucket],
               let tagged = runCoreMLEditTaggerLocked(model: tagger, bucket: bucket, text: trimmedRaw),
               !tagged.isEmpty
            {
                return (tagged, "CoreML ANE · Tier-2 Edit Tagger")
            }

            return ("", "Tier-1 Deterministic FastPolish")
        }
        let ms = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
        recordPolishDiagnostics(
            engine: fallbackOut.engine,
            latencyMs: ms,
            qwenOutput: fallbackOut.text.isEmpty ? nil : fallbackOut.text
        )
        return fallbackOut.text
    }

    /// Re-evaluates `16 kHz` mono PCM samples under an isolated ASR model (`0..=6`) and Qwen SLM configuration (`0..=5`) without mutating active IME session state.
    public func evaluateSamplesForDebug(
        samples16k: [Float],
        asrModelRaw: UInt32,
        qwenModeRaw: UInt32,
        qwenBackendRaw: UInt32,
        profileTag: UInt32,
        selectedText: String = ""
    ) -> (
        rawTranscript: String,
        deterministicText: String,
        finalText: String,
        asrBackendUsed: String,
        polishEngineUsed: String,
        asrLatencyMs: Double,
        polishLatencyMs: Double
    ) {
        let clampedASR = asrModelRaw <= 6 ? asrModelRaw : 0
        let clampedQwenMode = qwenModeRaw <= 3 ? qwenModeRaw : 0
        let clampedQwenBackend = qwenBackendRaw <= 5 ? qwenBackendRaw : 0

        let asrStartNs = DispatchTime.now().uptimeNanoseconds
        let asrResult = evaluateIsolatedASRForDebug(
            samples16k: samples16k,
            asrModelRaw: clampedASR
        )
        let asrLatencyMs = Double(DispatchTime.now().uptimeNanoseconds &- asrStartNs) / 1_000_000.0
        let rawTranscript = asrResult.transcript.trimmingCharacters(in: .whitespacesAndNewlines)

        guard !rawTranscript.isEmpty else {
            return (
                rawTranscript: "",
                deterministicText: "",
                finalText: "",
                asrBackendUsed: asrResult.backendUsed,
                polishEngineUsed: "Empty Transcript",
                asrLatencyMs: asrLatencyMs,
                polishLatencyMs: 0.0
            )
        }

        let polishStartNs = DispatchTime.now().uptimeNanoseconds
        let deterministicText = Self.computeDeterministicFastPolish(
            rawText: rawTranscript,
            profileTag: profileTag,
            selectedText: selectedText
        )

        if clampedQwenMode == 3 {
            let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
            return (
                rawTranscript: rawTranscript,
                deterministicText: deterministicText,
                finalText: rawTranscript,
                asrBackendUsed: asrResult.backendUsed,
                polishEngineUsed: "Bypass Raw (0 Polish)",
                asrLatencyMs: asrLatencyMs,
                polishLatencyMs: polishMs
            )
        }

        if clampedQwenMode == 2 {
            let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
            return (
                rawTranscript: rawTranscript,
                deterministicText: deterministicText,
                finalText: deterministicText,
                asrBackendUsed: asrResult.backendUsed,
                polishEngineUsed: "Tier-1 Deterministic FastPolish (Qwen Off)",
                asrLatencyMs: asrLatencyMs,
                polishLatencyMs: polishMs
            )
        }

        let shouldRunSLM: Bool
        if clampedQwenMode == 1 {
            shouldRunSLM = true
        } else {
            shouldRunSLM = Array(rawTranscript.utf8).withUnsafeBufferPointer { buf -> Bool in
                guard let base = buf.baseAddress else { return false }
                return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                    vf_should_invoke_slm_polish(ptr, buf.count, profileTag, false)
                }
            }
        }

        guard shouldRunSLM else {
            let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
            return (
                rawTranscript: rawTranscript,
                deterministicText: deterministicText,
                finalText: deterministicText,
                asrBackendUsed: asrResult.backendUsed,
                polishEngineUsed: "Tier-1 Deterministic FastPolish (Auto Router)",
                asrLatencyMs: asrLatencyMs,
                polishLatencyMs: polishMs
            )
        }

        if clampedQwenBackend == 2 || clampedQwenBackend == 4 || clampedQwenBackend == 5 {
            let effectiveModeTag: UInt32 = (clampedQwenMode == 1) ? 1 : 0
            if let preview = Self.invokeNcnnPolishPreviewFFI(
                modelsDirectory: ncnnModelsDirectory,
                rawText: rawTranscript,
                profileTag: profileTag,
                selectedText: selectedText,
                qwenModeTag: effectiveModeTag,
                qwenBackendTag: clampedQwenBackend
            ),
            !preview.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            {
                let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
                let engineLabel = (preview.tierRaw == 3)
                    ? Self.ncnnSLMBackendLabel(forBackendRaw: clampedQwenBackend)
                    : "ncnn · Tier-1 FastPolish"
                return (
                    rawTranscript: rawTranscript,
                    deterministicText: deterministicText,
                    finalText: preview.text,
                    asrBackendUsed: asrResult.backendUsed,
                    polishEngineUsed: engineLabel,
                    asrLatencyMs: asrLatencyMs,
                    polishLatencyMs: polishMs
                )
            }
            let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
            return (
                rawTranscript: rawTranscript,
                deterministicText: deterministicText,
                finalText: deterministicText,
                asrBackendUsed: asrResult.backendUsed,
                polishEngineUsed: "Tier-1 Deterministic FastPolish (ncnn Fallback)",
                asrLatencyMs: asrLatencyMs,
                polishLatencyMs: polishMs
            )
        }

        #if arch(arm64)
        let allowCoreMLQwen = (speechOverride == nil) || (explicitModelDirectory != nil)
        if #available(macOS 15.0, *),
           allowCoreMLQwen,
           hardwareProfile.supportsTier3SpeculativeSLM,
           Self.hostHasNeuralEngineComputeDevice
        {
            let profile = ANEPolishProfile(rawValue: profileTag) ?? .proseDocument
            let candidateSpecs = preferredCoreMLQwenSpecs(forBackendRaw: clampedQwenBackend)
            for spec in candidateSpecs {
                if let qwenEngine = resolveOrLoadQwenANEEngine(
                    spec: spec,
                    blockingForSelectionCommand: true
                ) {
                    let (maxTokens, budgetMs) = Self.coreMLQwenLimits(
                        for: spec,
                        profile: profile,
                        isDebugEvaluation: true
                    )
                    if let rewritten = try? qwenEngine.rewrite(
                        rawText: rawTranscript,
                        profile: profile,
                        selectedText: selectedText,
                        maxNewTokens: maxTokens,
                        budgetMillis: budgetMs
                    ),
                    !rewritten.text.isEmpty
                    {
                        let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
                        return (
                            rawTranscript: rawTranscript,
                            deterministicText: deterministicText,
                            finalText: rewritten.text,
                            asrBackendUsed: asrResult.backendUsed,
                            polishEngineUsed: spec.displayName,
                            asrLatencyMs: asrLatencyMs,
                            polishLatencyMs: polishMs
                        )
                    }
                }
            }
        }
        #endif

        if clampedQwenBackend == 0,
           let preview = Self.invokeNcnnPolishPreviewFFI(
               modelsDirectory: ncnnModelsDirectory,
               rawText: rawTranscript,
               profileTag: profileTag,
               selectedText: selectedText,
               qwenModeTag: (clampedQwenMode == 1) ? 1 : 0,
               qwenBackendTag: 0
           ),
           !preview.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        {
            let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
            let engineLabel = (preview.tierRaw == 3)
                ? Self.ncnnSLMBackendLabel(forBackendRaw: 0, modelsDirectory: ncnnModelsDirectory)
                : "ncnn · Tier-1 FastPolish"
            return (
                rawTranscript: rawTranscript,
                deterministicText: deterministicText,
                finalText: preview.text,
                asrBackendUsed: asrResult.backendUsed,
                polishEngineUsed: engineLabel,
                asrLatencyMs: asrLatencyMs,
                polishLatencyMs: polishMs
            )
        }

        let polishMs = Double(DispatchTime.now().uptimeNanoseconds &- polishStartNs) / 1_000_000.0
        return (
            rawTranscript: rawTranscript,
            deterministicText: deterministicText,
            finalText: deterministicText,
            asrBackendUsed: asrResult.backendUsed,
            polishEngineUsed: "Tier-1 Deterministic FastPolish",
            asrLatencyMs: asrLatencyMs,
            polishLatencyMs: polishMs
        )
    }

    /// Executes an isolated host ASR pass (`CoreML ANE SenseVoiceSmall-INT8` or `Apple On-Device Speech`) for `VfEvalHostBridgeVTable.transcribe_asr` without mutating active IME session state.
    public func evaluateHostASRForEval(
        samples16k: [Float],
        asrModelTag: UInt32,
        hotwordsJSON: String = "[]"
    ) -> Result<(transcript: String, latencyMs: Double), Error> {
        let clampedASR = asrModelTag <= 6 ? asrModelTag : 0
        _ = hotwordsJSON
        let startNs = DispatchTime.now().uptimeNanoseconds
        let result = evaluateIsolatedASRForDebug(
            samples16k: samples16k,
            asrModelRaw: clampedASR
        )
        let latencyMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
        if result.transcript.isEmpty && result.backendUsed.hasSuffix("Unavailable") {
            return .failure(
                NSError(
                    domain: "com.voxflow.coreml.eval",
                    code: -3,
                    userInfo: [NSLocalizedDescriptionKey: "\(result.backendUsed) on this host"]
                )
            )
        }
        return .success((result.transcript.trimmingCharacters(in: .whitespacesAndNewlines), latencyMs))
    }

    /// Executes an isolated host CoreML ANE Qwen SLM pass (`Qwen3-0.6B-LUT6` or `Qwen3-4B-LUT4`) for `VfEvalHostBridgeVTable.polish_slm` without mutating active IME session state.
    public func evaluateHostSLMForEval(
        rawText: String,
        qwenBackendTag: UInt32,
        profileTag: UInt32,
        selectedText: String = ""
    ) -> Result<(polishedText: String, latencyMs: Double), Error> {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .success(("", 0.0))
        }
        let clampedBackend = qwenBackendTag <= 5 ? qwenBackendTag : 0
        let startNs = DispatchTime.now().uptimeNanoseconds

        if let customPolish = speechOverride?.onPolishSLM {
            let out = customPolish(trimmed, clampedBackend, profileTag, selectedText)
            let latencyMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            return .success((out, latencyMs))
        }

        #if arch(arm64)
        let allowCoreMLQwen = (speechOverride == nil) || (explicitModelDirectory != nil)
        if #available(macOS 15.0, *),
           allowCoreMLQwen,
           hardwareProfile.supportsTier3SpeculativeSLM,
           Self.hostHasNeuralEngineComputeDevice
        {
            let profile = ANEPolishProfile(rawValue: profileTag) ?? .proseDocument
            let candidateSpecs = preferredCoreMLQwenSpecs(forBackendRaw: clampedBackend)
            for spec in candidateSpecs {
                if let qwenEngine = resolveOrLoadQwenANEEngine(
                    spec: spec,
                    blockingForSelectionCommand: true
                ) {
                    let (maxTokens, budgetMs) = Self.coreMLQwenLimits(
                        for: spec,
                        profile: profile,
                        isDebugEvaluation: true
                    )
                    do {
                        let rewritten = try qwenEngine.rewrite(
                            rawText: trimmed,
                            profile: profile,
                            selectedText: selectedText,
                            maxNewTokens: maxTokens,
                            budgetMillis: budgetMs
                        )
                        let latencyMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
                        return .success((rewritten.text, latencyMs))
                    } catch {
                        return .failure(error)
                    }
                }
            }
        }
        #endif

        if speechOverride != nil {
            let deterministic = Self.computeDeterministicFastPolish(
                rawText: trimmed,
                profileTag: profileTag,
                selectedText: selectedText
            )
            let latencyMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            return .success((deterministic, latencyMs))
        }

        if clampedBackend == 0 {
            if let preview = Self.invokeNcnnPolishPreviewFFI(
                modelsDirectory: ncnnModelsDirectory,
                rawText: trimmed,
                profileTag: profileTag,
                selectedText: selectedText,
                qwenModeTag: 1,
                qwenBackendTag: 0
            ),
            !preview.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            {
                let latencyMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
                return .success((preview.text, latencyMs))
            }
            let latencyMs = Double(DispatchTime.now().uptimeNanoseconds &- startNs) / 1_000_000.0
            return .success(("", latencyMs))
        }

        let missingName = (clampedBackend == 3)
            ? "CoreML ANE · Qwen3-4B-LUT4 (qwen3-4b-ane)"
            : "CoreML ANE · Qwen3-0.6B-LUT6 (qwen3-0.6b-ane)"
        return .failure(
            NSError(
                domain: "com.voxflow.coreml.eval",
                code: -3,
                userInfo: [NSLocalizedDescriptionKey: "\(missingName) bundle is not installed"]
            )
        )
    }

    /// True when `spec` is installed in any CoreML ANE search root visible to this runner (`modelDirectory` or `~/Library/Application Support/VoxFlow/models/coreml-ane`).
    @available(macOS 15.0, *)
    public func hasInstalledCoreMLQwenBundle(spec: QwenANEModelSpec) -> Bool {
        resolveCoreMLQwenRootDirectory(for: spec) != nil
    }

    @available(macOS 15.0, *)
    private func candidateCoreMLQwenRootDirectories() -> [URL] {
        var candidates: [URL] = []
        let primaryDir = aneSerialQueue.sync { activeModelDirectoryLocked() }
        candidates.append(primaryDir)

        if let explicitNcnn = debugStateBox.withLock({ $0.explicitNcnnModelsDirectory }) {
            candidates.append(explicitNcnn.appendingPathComponent("coreml-ane", isDirectory: true))
        }

        if explicitModelDirectory == nil {
            candidates.append(Self.defaultUserDownloadedCoreMLDirectory())
            if let userSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
                candidates.append(
                    userSupport
                        .appendingPathComponent("VoxFlow", isDirectory: true)
                        .appendingPathComponent("CoreMLModels", isDirectory: true)
                )
            }
            if let resolvedNcnn = ncnnModelsDirectory {
                candidates.append(resolvedNcnn.appendingPathComponent("coreml-ane", isDirectory: true))
            }
        }

        var unique: [URL] = []
        var seenPaths = Set<String>()
        for candidate in candidates {
            let norm = candidate.standardizedFileURL.path
            if seenPaths.insert(norm).inserted {
                unique.append(candidate)
            }
        }
        return unique
    }

    @available(macOS 15.0, *)
    private func resolveCoreMLQwenRootDirectory(for spec: QwenANEModelSpec) -> URL? {
        for candidate in candidateCoreMLQwenRootDirectories()
            where CoreMLQwenANEEngine.hasCompleteBundle(at: candidate, spec: spec)
        {
            return candidate
        }
        return nil
    }

    @available(macOS 15.0, *)
    private func preferredCoreMLQwenSpecs(forBackendRaw backendRaw: UInt32) -> [QwenANEModelSpec] {
        switch backendRaw {
        case 1:
            return [.qwen3_0_6b]
        case 3:
            return [.qwen3_4b]
        case 0:
            var ordered: [QwenANEModelSpec] = []
            if resolveCoreMLQwenRootDirectory(for: .qwen3_4b) != nil {
                ordered.append(.qwen3_4b)
            }
            if resolveCoreMLQwenRootDirectory(for: .qwen3_0_6b) != nil {
                ordered.append(.qwen3_0_6b)
            }
            return ordered
        default:
            return []
        }
    }

    @available(macOS 15.0, *)
    private static func coreMLQwenLimits(
        for spec: QwenANEModelSpec,
        profile: ANEPolishProfile,
        isDebugEvaluation: Bool
    ) -> (maxTokens: Int, budgetMillis: UInt64) {
        if spec == .qwen3_4b {
            let maxTok = (profile == .selectedTextCommand) ? 160 : 128
            let budget: UInt64 = (profile == .selectedTextCommand) ? 6_000 : 4_500
            return (maxTok, budget)
        }
        let maxTok = (profile == .selectedTextCommand) ? 128 : 96
        let budget: UInt64 = (profile == .selectedTextCommand) ? 3_500 : (isDebugEvaluation ? 2_500 : 2_000)
        return (maxTok, budget)
    }

    @available(macOS 15.0, *)
    private func schedulePreferredQwenANELoadIfAvailable() {
        if resolveCoreMLQwenRootDirectory(for: .qwen3_4b) != nil {
            scheduleQwenANELoadIfAvailable(spec: .qwen3_4b)
        } else if resolveCoreMLQwenRootDirectory(for: .qwen3_0_6b) != nil {
            scheduleQwenANELoadIfAvailable(spec: .qwen3_0_6b)
        }
    }

    @available(macOS 15.0, *)
    private func scheduleQwenANELoadIfAvailable(spec: QwenANEModelSpec) {
        guard (speechOverride == nil || explicitModelDirectory != nil),
              hardwareProfile.supportsTier3SpeculativeSLM,
              Self.hostHasNeuralEngineComputeDevice,
              let rootDir = resolveCoreMLQwenRootDirectory(for: spec)
        else {
            return
        }
        let rootPath = rootDir.standardizedFileURL.path
        let shouldStart = qwenStateBox.withLock { stateMap -> Bool in
            var entry = stateMap[spec] ?? QwenSLMState()
            guard entry.engine == nil, !entry.loading, entry.failedRootPath != rootPath else {
                return false
            }
            entry.loading = true
            entry.failedRootPath = nil
            stateMap[spec] = entry
            return true
        }
        guard shouldStart else { return }

        let units = hardwareProfile.mlComputeUnits
        let log = logger
        slmLoaderQueue.async { [weak self] in
            guard let self else { return }
            do {
                let loaded = try CoreMLQwenANEEngine(
                    coremlRootDirectory: rootDir,
                    spec: spec,
                    computeUnits: units
                )
                self.qwenStateBox.withLock { stateMap in
                    var entry = stateMap[spec] ?? QwenSLMState()
                    entry.engine = loaded
                    entry.loading = false
                    entry.failedRootPath = nil
                    stateMap[spec] = entry
                }
                log.info("Loaded \(spec.displayName, privacy: .public) SLM engine in background")
            } catch {
                self.qwenStateBox.withLock { stateMap in
                    var entry = stateMap[spec] ?? QwenSLMState()
                    entry.loading = false
                    entry.failedRootPath = rootPath
                    stateMap[spec] = entry
                }
                log.error("Failed loading \(spec.displayName, privacy: .public): \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    @available(macOS 15.0, *)
    private func resolveOrLoadQwenANEEngine(
        spec: QwenANEModelSpec,
        blockingForSelectionCommand: Bool
    ) -> CoreMLQwenANEEngine? {
        let current = qwenStateBox.withLock { $0[spec] ?? QwenSLMState() }
        if let ready = current.engine {
            return ready
        }
        guard let rootDir = resolveCoreMLQwenRootDirectory(for: spec) else {
            return nil
        }
        let rootPath = rootDir.standardizedFileURL.path
        if current.failedRootPath == rootPath {
            return nil
        }
        if !blockingForSelectionCommand {
            scheduleQwenANELoadIfAvailable(spec: spec)
            return nil
        }
        if current.loading {
            slmLoaderQueue.sync {}
            return qwenStateBox.withLock { $0[spec]?.engine }
        }
        scheduleQwenANELoadIfAvailable(spec: spec)
        slmLoaderQueue.sync {}
        return qwenStateBox.withLock { $0[spec]?.engine }
    }

    /// Builds a Kaldi-scaled (`x 32768.0`) `[1, N]` FP32 `MLMultiArray` padded to `SenseVoicePreprocessor` `RangeDims [3200, 480000]`.
    public static func makeScaledPreprocessorWaveform<S: RandomAccessCollection>(
        samples16k: S
    ) throws -> MLMultiArray where S.Element == Float, S.Index == Int {
        let rawCount = samples16k.count
        let clampedCount = min(max(0, rawCount), senseVoiceMaxWaveformSamples)
        let targetCount = max(senseVoiceMinWaveformSamples, clampedCount)

        let waveform = try MLMultiArray(
            shape: [1, NSNumber(value: targetCount)],
            dataType: .float32
        )
        let stride1 = waveform.strides[1].intValue
        let dst = waveform.dataPointer.assumingMemoryBound(to: Float.self)
        var scale = senseVoiceWaveformScale

        if stride1 == 1 {
            let contiguous = Array(samples16k.prefix(clampedCount))
            if !contiguous.isEmpty {
                contiguous.withUnsafeBufferPointer { src in
                    if let base = src.baseAddress {
                        vDSP_vsmul(base, 1, &scale, dst, 1, vDSP_Length(contiguous.count))
                    }
                }
            }
            if targetCount > clampedCount {
                memset(
                    dst.advanced(by: clampedCount),
                    0,
                    (targetCount - clampedCount) * MemoryLayout<Float>.size
                )
            }
        } else {
            let startIdx = samples16k.startIndex
            for i in 0..<clampedCount {
                dst[i * stride1] = samples16k[startIdx + i] * scale
            }
            for i in clampedCount..<targetCount {
                dst[i * stride1] = 0.0
            }
        }
        return waveform
    }

    /// Copies `validFrames` rows (`[frameOffset ..< frameOffset + validFrames]`) from `features` (`[1, T_all, 560]`) into a zero-padded `[1, bucketFrames, 560]` FP32 `MLMultiArray` respecting source and destination `strides`.
    public static func copyFeaturesToPaddedSpeechBucket(
        features: MLMultiArray,
        frameOffset: Int = 0,
        validFrames: Int,
        bucketFrames: Int,
        featureDim: Int = senseVoiceFeatureDim
    ) throws -> MLMultiArray {
        let safeBucket = max(1, bucketFrames)
        let safeDim = max(1, featureDim)
        let speech = try MLMultiArray(
            shape: [1, NSNumber(value: safeBucket), NSNumber(value: safeDim)],
            dataType: .float32
        )

        let spS1 = speech.strides[1].intValue
        let spS2 = speech.strides[2].intValue
        let dst = speech.dataPointer.assumingMemoryBound(to: Float.self)

        if spS2 == 1 {
            for row in 0..<safeBucket {
                memset(dst.advanced(by: row * spS1), 0, safeDim * MemoryLayout<Float>.size)
            }
        } else {
            for row in 0..<safeBucket {
                for col in 0..<safeDim {
                    dst[row * spS1 + col * spS2] = 0.0
                }
            }
        }

        guard features.shape.count == 3 else {
            return speech
        }
        let totalSourceFrames = features.shape[1].intValue
        let sourceDim = min(safeDim, features.shape[2].intValue)
        let copyFrames = min(max(0, validFrames), min(safeBucket, max(0, totalSourceFrames - frameOffset)))
        guard copyFrames > 0, sourceDim > 0 else {
            return speech
        }

        let fS1 = features.strides[1].intValue
        let fS2 = features.strides[2].intValue

        switch features.dataType {
        case .float32:
            let src = features.dataPointer.assumingMemoryBound(to: Float.self)
            if fS2 == 1 && spS2 == 1 {
                for row in 0..<copyFrames {
                    memcpy(
                        dst.advanced(by: row * spS1),
                        src.advanced(by: (frameOffset + row) * fS1),
                        sourceDim * MemoryLayout<Float>.size
                    )
                }
            } else {
                for row in 0..<copyFrames {
                    let srcRowBase = (frameOffset + row) * fS1
                    let dstRowBase = row * spS1
                    for col in 0..<sourceDim {
                        dst[dstRowBase + col * spS2] = src[srcRowBase + col * fS2]
                    }
                }
            }
        case .float16:
            let srcU16 = features.dataPointer.assumingMemoryBound(to: UInt16.self)
            if fS2 == 1 && spS2 == 1 {
                for row in 0..<copyFrames {
                    convertPlanarFP16ToFP32(
                        src: srcU16.advanced(by: (frameOffset + row) * fS1),
                        dst: dst.advanced(by: row * spS1),
                        count: sourceDim
                    )
                }
            } else {
                var rowU16 = [UInt16](repeating: 0, count: sourceDim)
                var rowF32 = [Float](repeating: 0.0, count: sourceDim)
                for row in 0..<copyFrames {
                    let srcRowBase = (frameOffset + row) * fS1
                    for col in 0..<sourceDim {
                        rowU16[col] = srcU16[srcRowBase + col * fS2]
                    }
                    rowU16.withUnsafeBufferPointer { uBuf in
                        rowF32.withUnsafeMutableBufferPointer { fBuf in
                            if let uBase = uBuf.baseAddress, let fBase = fBuf.baseAddress {
                                convertPlanarFP16ToFP32(src: uBase, dst: fBase, count: sourceDim)
                            }
                        }
                    }
                    let dstRowBase = row * spS1
                    for col in 0..<sourceDim {
                        dst[dstRowBase + col * spS2] = rowF32[col]
                    }
                }
            }
        default:
            for row in 0..<copyFrames {
                let dstRowBase = row * spS1
                for col in 0..<sourceDim {
                    let idx: [NSNumber] = [0, NSNumber(value: frameOffset + row), NSNumber(value: col)]
                    dst[dstRowBase + col * spS2] = features[idx].floatValue
                }
            }
        }
        return speech
    }

    /// Computes stride-safe per-frame argmax IDs over `0..<min(validFrames, logitsFrames)` for `.float16` or `.float32` `ctc_logits`, rejecting any `NaN` or non-finite winning logit (`FluidAudio` CPU/GPU FP16 `NaN` erratum guard).
    public static func argmaxSenseVoiceLogits(
        logits: MLMultiArray,
        validFrames: Int,
        vocabularyCount: Int = senseVoiceVocabularySize,
        scratchRow: inout [Float]
    ) -> SenseVoiceLogitsScanResult {
        guard logits.shape.count == 3 else {
            return .invalidShape
        }
        let logitsFrames = logits.shape[1].intValue
        let vocab = min(logits.shape[2].intValue, vocabularyCount)
        let frames = min(max(0, validFrames), logitsFrames)
        guard frames > 0, vocab > 0 else {
            return .ok([])
        }

        let s1 = logits.strides[1].intValue
        let s2 = logits.strides[2].intValue
        if scratchRow.count < vocab {
            scratchRow = [Float](repeating: 0.0, count: vocab)
        }

        var tokenIDs = [Int]()
        tokenIDs.reserveCapacity(frames)

        switch logits.dataType {
        case .float32:
            let base = logits.dataPointer.assumingMemoryBound(to: Float.self)
            for frame in 0..<frames {
                let rowStart = base.advanced(by: frame * s1)
                var maxVal: Float = 0.0
                var bestIdx: vDSP_Length = 0
                if s2 == 1 {
                    if frame == 0 || frame == min(senseVoiceQueryTokenFrames, frames - 1) {
                        var sum: Float = 0.0
                        vDSP_sve(rowStart, 1, &sum, vDSP_Length(vocab))
                        if sum.isNaN {
                            return .nanOrInfiniteDetected
                        }
                    }
                    vDSP_maxvi(rowStart, 1, &maxVal, &bestIdx, vDSP_Length(vocab))
                } else {
                    for col in 0..<vocab {
                        scratchRow[col] = rowStart[col * s2]
                    }
                    let nanFound = scratchRow.withUnsafeBufferPointer { buf -> Bool in
                        guard let ptr = buf.baseAddress else { return true }
                        if frame == 0 || frame == min(senseVoiceQueryTokenFrames, frames - 1) {
                            var sum: Float = 0.0
                            vDSP_sve(ptr, 1, &sum, vDSP_Length(vocab))
                            if sum.isNaN {
                                return true
                            }
                        }
                        vDSP_maxvi(ptr, 1, &maxVal, &bestIdx, vDSP_Length(vocab))
                        return false
                    }
                    if nanFound {
                        return .nanOrInfiniteDetected
                    }
                }
                guard maxVal.isFinite else {
                    return .nanOrInfiniteDetected
                }
                tokenIDs.append(Int(bestIdx))
            }

        case .float16:
            let baseU16 = logits.dataPointer.assumingMemoryBound(to: UInt16.self)
            var stridedU16 = (s2 == 1) ? [] : [UInt16](repeating: 0, count: vocab)
            for frame in 0..<frames {
                let rowU16 = baseU16.advanced(by: frame * s1)
                var maxVal: Float = 0.0
                var bestIdx: vDSP_Length = 0
                let nanFound: Bool
                if s2 == 1 {
                    nanFound = scratchRow.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                        guard let dstPtr = dstBuf.baseAddress else { return true }
                        convertPlanarFP16ToFP32(src: rowU16, dst: dstPtr, count: vocab)
                        if frame == 0 || frame == min(senseVoiceQueryTokenFrames, frames - 1) {
                            var sum: Float = 0.0
                            vDSP_sve(dstPtr, 1, &sum, vDSP_Length(vocab))
                            if sum.isNaN {
                                return true
                            }
                        }
                        vDSP_maxvi(dstPtr, 1, &maxVal, &bestIdx, vDSP_Length(vocab))
                        return false
                    }
                } else {
                    for col in 0..<vocab {
                        stridedU16[col] = rowU16[col * s2]
                    }
                    nanFound = stridedU16.withUnsafeBufferPointer { srcBuf -> Bool in
                        scratchRow.withUnsafeMutableBufferPointer { dstBuf -> Bool in
                            guard let srcPtr = srcBuf.baseAddress,
                                  let dstPtr = dstBuf.baseAddress
                            else {
                                return true
                            }
                            convertPlanarFP16ToFP32(src: srcPtr, dst: dstPtr, count: vocab)
                            if frame == 0 || frame == min(senseVoiceQueryTokenFrames, frames - 1) {
                                var sum: Float = 0.0
                                vDSP_sve(dstPtr, 1, &sum, vDSP_Length(vocab))
                                if sum.isNaN {
                                    return true
                                }
                            }
                            vDSP_maxvi(dstPtr, 1, &maxVal, &bestIdx, vDSP_Length(vocab))
                            return false
                        }
                    }
                }
                if nanFound || !maxVal.isFinite {
                    return .nanOrInfiniteDetected
                }
                tokenIDs.append(Int(bestIdx))
            }

        default:
            return .invalidShape
        }

        return .ok(tokenIDs)
    }

    /// Greedy CTC decoder: collapses consecutive identical token IDs, drops blank `0`, detokenizes SentencePiece `\u{2581}` (`▁`), strips `<|[^|]*|>` query/emotion/event tags, and trims whitespace.
    public static func decodeSenseVoiceCTCTokenIDs(
        _ frameTokenIDs: [Int],
        vocabulary: [String]
    ) -> String {
        guard !frameTokenIDs.isEmpty, !vocabulary.isEmpty else {
            return ""
        }
        var rawPieces = ""
        rawPieces.reserveCapacity(frameTokenIDs.count * 3)
        var previousID = -1
        var sawNoSpeechTag = false

        for id in frameTokenIDs {
            defer { previousID = id }
            guard id != 0, id != previousID, id > 0, id < vocabulary.count else {
                continue
            }
            let piece = vocabulary[id]
            if piece == "<unk>" || piece == "<s>" || piece == "</s>" {
                continue
            }
            if piece == "<|nospeech|>" {
                sawNoSpeechTag = true
                continue
            }
            rawPieces.append(piece)
        }

        let detokenized = rawPieces
            .replacingOccurrences(of: "\u{2581}", with: " ")
            .replacingOccurrences(of: "<\\|[^|]*\\|>", with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)

        if sawNoSpeechTag && detokenized.isEmpty {
            return ""
        }
        return detokenized
    }

    /// Loads and validates `vocab.json` (`25,055` SentencePiece token strings, blank id `0`).
    public static func loadSenseVoiceVocabulary(from vocabURL: URL) throws -> [String] {
        let data = try Data(contentsOf: vocabURL)
        guard let tokens = try JSONSerialization.jsonObject(with: data) as? [String],
              tokens.count == senseVoiceVocabularySize
        else {
            throw NSError(
                domain: "com.voxflow.coreml.sensevoice",
                code: -2,
                userInfo: [NSLocalizedDescriptionKey: "Expected vocab.json array of \(senseVoiceVocabularySize) strings"]
            )
        }
        return tokens
    }

    private static func convertPlanarFP16ToFP32(
        src: UnsafePointer<UInt16>,
        dst: UnsafeMutablePointer<Float>,
        count: Int
    ) {
        guard count > 0 else { return }
        var srcBuffer = vImage_Buffer(
            data: UnsafeMutableRawPointer(mutating: src),
            height: 1,
            width: vImagePixelCount(count),
            rowBytes: count * MemoryLayout<UInt16>.size
        )
        var dstBuffer = vImage_Buffer(
            data: UnsafeMutableRawPointer(dst),
            height: 1,
            width: vImagePixelCount(count),
            rowBytes: count * MemoryLayout<Float>.size
        )
        vImageConvert_Planar16FtoPlanarF(&srcBuffer, &dstBuffer, 0)
    }

    private static func extractEncoderBuckets(from encoder: MLModel) -> [Int] {
        guard let constraint = encoder.modelDescription.inputDescriptionsByName["speech"]?.multiArrayConstraint else {
            return senseVoiceDefaultBuckets
        }
        let shapes: [[NSNumber]]
        switch constraint.shapeConstraint.type {
        case .enumerated:
            shapes = constraint.shapeConstraint.enumeratedShapes
        case .unspecified:
            shapes = [constraint.shape]
        default:
            return senseVoiceDefaultBuckets
        }
        // SenseVoiceSmall_int8.mlmodelc bucket 1800 (1804x1804 SANM attention) exceeds ANE SRAM tile limits and spills to CPU where FP16 activations overflow to NaN; cap runtime buckets at <= 1024.
        let buckets = Set(shapes.compactMap { $0.count == 3 ? $0[1].intValue : nil })
            .filter { $0 > 0 && $0 <= senseVoiceMaxANEBucketFrames }
            .sorted()
        return buckets.isEmpty ? senseVoiceDefaultBuckets : buckets
    }

    private static func findQuietestValleySplitIndex(in samples: [Float]) -> Int {
        let win = nonStreamingValleyWindowSamples16k
        guard samples.count > win * 2 else {
            return max(1, samples.count / 2)
        }
        let searchStart = min(nonStreamingValleySearchStartSamples16k, samples.count - win)
        let searchEnd = samples.count - win
        guard searchStart < searchEnd else {
            return max(1, samples.count - win)
        }
        var bestCenter = (searchStart + searchEnd) / 2
        var bestEnergy = Float.greatestFiniteMagnitude
        let step = 512
        var start = searchStart
        while start <= searchEnd {
            var meanSq: Float = 0.0
            samples.withUnsafeBufferPointer { buf in
                if let base = buf.baseAddress {
                    vDSP_measqv(base.advanced(by: start), 1, &meanSq, vDSP_Length(win))
                }
            }
            if meanSq < bestEnergy {
                bestEnergy = meanSq
                bestCenter = start + win / 2
            }
            start += step
        }
        return min(max(1, bestCenter), samples.count - 1)
    }

    private static func joinTranscriptChunks(_ chunks: [String]) -> String {
        var combined = ""
        for rawChunk in chunks {
            let chunk = rawChunk.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !chunk.isEmpty else { continue }
            if combined.isEmpty {
                combined = chunk
                continue
            }
            if let lastScalar = combined.unicodeScalars.last,
               let firstScalar = chunk.unicodeScalars.first,
               lastScalar.isASCII,
               firstScalar.isASCII,
               !".!?,;:)]}".unicodeScalars.contains(firstScalar)
            {
                combined.append(" ")
            }
            combined.append(chunk)
        }
        return combined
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

    private func activeModelDirectoryLocked() -> URL {
        Self.resolveCoreMLModelsDirectory(
            explicitDirectory: explicitModelDirectory,
            environment: environmentOverrides
        )
    }

    private func publishRuntimeStatusLocked(_ backendKind: ANEBackendKind) {
        let next = ANERuntimeStatus(
            backendKind: backendKind,
            chipGeneration: hardwareProfile.chipGeneration
        )
        let changed = runtimeStatusBox.withLock { current -> Bool in
            guard current != next else { return false }
            current = next
            return true
        }
        if changed, let observer = statusObserverBox.withLock({ $0 }) {
            observer(next)
        }
    }

    private func markCoreMLANEUnavailableLocked(reason: String) {
        senseVoicePipeline = nil
        coremlANEUnavailableOnHost = true
        unavailableOnHostBox.withLock { $0 = true }
        logger.warning("CoreML ANE SenseVoiceSmall INT8 unavailable on this host (\(reason, privacy: .public)); falling back to ncnn SIMD")
        publishRuntimeStatusLocked(.ncnnSIMD)
    }

    private func executeBackgroundLoadOnLoaderQueue() {
        let snapshot: (
            dir: URL,
            hasPipeline: Bool,
            hasVAD: Bool,
            vadDisabled: Bool,
            unavailable: Bool
        ) = aneSerialQueue.sync {
            (
                activeModelDirectoryLocked(),
                senseVoicePipeline != nil,
                vadModel != nil,
                vadCoreMLDisabled,
                coremlANEUnavailableOnHost
            )
        }

        if speechOverride == nil && !snapshot.hasPipeline && !snapshot.unavailable {
            warmupPhaseBox.withLock { $0 = .warmingUp }
            #if arch(arm64)
            if Self.hostHasNeuralEngineComputeDevice && Self.hasCompleteSenseVoiceCoreMLBundle(at: snapshot.dir) {
                publishRuntimeStatusLocked(.warmingUpCoreMLANE)
            }
            #endif
        }

        var loadedPipeline: SenseVoiceCoreMLPipeline?
        var aneWarmupDetectedNaN = false

        #if arch(arm64)
        if speechOverride == nil,
           !snapshot.unavailable,
           !snapshot.hasPipeline,
           Self.hostHasNeuralEngineComputeDevice,
           Self.hasCompleteSenseVoiceCoreMLBundle(at: snapshot.dir)
        {
            switch Self.loadAndVerifySenseVoiceCoreMLPipeline(at: snapshot.dir, logger: logger) {
            case .ready(let pipeline):
                loadedPipeline = pipeline
            case .nanDetected:
                aneWarmupDetectedNaN = true
            case .failed:
                break
            }
        }
        #endif

        var loadedVADModel: MLModel?
        var disableCoreMLVAD = false
        if !snapshot.hasVAD && !snapshot.vadDisabled {
            let unifiedURL = snapshot.dir.appendingPathComponent(Self.sileroVADUnifiedBundleName, isDirectory: true)
            if FileManager.default.fileExists(atPath: unifiedURL.path) {
                let units: MLComputeUnits = Self.hostHasNeuralEngineComputeDevice ? .cpuAndNeuralEngine : .cpuOnly
                if let verified = Self.loadAndSelfTestUnifiedSileroVAD(
                    at: unifiedURL,
                    computeUnits: units,
                    logger: logger
                ) {
                    loadedVADModel = verified
                } else {
                    disableCoreMLVAD = true
                }
            } else {
                let legacyURL = snapshot.dir.appendingPathComponent("SileroVAD.mlmodelc", isDirectory: true)
                if FileManager.default.fileExists(atPath: legacyURL.path) {
                    let cfg = hardwareProfile.makeModelConfiguration()
                    loadedVADModel = try? MLModel(contentsOf: legacyURL, configuration: cfg)
                }
            }
        }

        aneSerialQueue.sync {
            vadLoadProbedOnce = true
            if disableCoreMLVAD {
                vadModel = nil
                vadCoreMLDisabled = true
            } else if let vad = loadedVADModel, vadModel == nil, !vadCoreMLDisabled {
                vadModel = vad
            }

            if aneWarmupDetectedNaN {
                markCoreMLANEUnavailableLocked(reason: "SenseVoiceSmall_int8 bucket-128 warmup produced NaN")
            } else if let pipeline = loadedPipeline {
                senseVoicePipeline = pipeline
                let activeOverride = debugStateBox.withLock { $0.asrModelOverrideRaw }
                if activeOverride == 0 || activeOverride == 1 {
                    if let handle = multilingualASRHandle {
                        vf_multilingual_asr_destroy(handle)
                        multilingualASRHandle = nil
                    }
                    publishRuntimeStatusLocked(.coremlANE)
                }
                logger.info("Loaded CoreML ANE SenseVoiceSmall INT8 and verified finite bucket-128 prediction")
            }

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
            warmupPhaseBox.withLock { $0 = .finished }

            if senseVoicePipeline == nil && streamingASRModels.isEmpty && finalASRModels.isEmpty {
                if ensureMultilingualASRLocked() != nil {
                    publishRuntimeStatusLocked(.ncnnSIMD)
                } else if SFSpeechRecognizer.authorizationStatus() == .authorized && resolveOnDeviceRecognizerLocked() != nil {
                    publishRuntimeStatusLocked(.speechFrameworkFallback)
                } else {
                    publishRuntimeStatusLocked(.downloadingModels)
                }
            }
        }

        #if arch(arm64)
        if #available(macOS 15.0, *) {
            schedulePreferredQwenANELoadIfAvailable()
        }
        #endif
    }

    // FluidAudio SenseVoice hardware law: SenseVoiceSmall_int8.mlmodelc produces 0 NaN on the Apple Neural Engine and all-NaN when CoreML spills to CPU/GPU; executing one real bucket-128 prediction both pre-warms aned and proves ANE execution without hitting DefaultShapes [1, 1800, 560].
    private static func loadAndVerifySenseVoiceCoreMLPipeline(
        at dir: URL,
        logger: Logger
    ) -> SenseVoicePipelineLoadResult {
        let cpuConfig = MLModelConfiguration()
        cpuConfig.computeUnits = .cpuOnly
        let aneConfig = MLModelConfiguration()
        aneConfig.computeUnits = .cpuAndNeuralEngine

        let preprocURL = dir.appendingPathComponent("SenseVoicePreprocessor.mlmodelc", isDirectory: true)
        let encoderURL = dir.appendingPathComponent("SenseVoiceSmall_int8.mlmodelc", isDirectory: true)
        let vocabURL = dir.appendingPathComponent("vocab.json", isDirectory: false)

        do {
            let preproc = try MLModel(contentsOf: preprocURL, configuration: cpuConfig)
            let encoder = try MLModel(contentsOf: encoderURL, configuration: aneConfig)
            let vocab = try loadSenseVoiceVocabulary(from: vocabURL)
            let buckets = extractEncoderBuckets(from: encoder)
            let warmupBucket = buckets.first(where: { $0 >= senseVoiceWarmupBucketFrames })
                ?? buckets.first
                ?? senseVoiceWarmupBucketFrames

            let warmupSamples = [Float](repeating: 0.0, count: senseVoiceMinWaveformSamples)
            let waveform = try makeScaledPreprocessorWaveform(samples16k: warmupSamples)
            let preprocInput = try MLDictionaryFeatureProvider(
                dictionary: ["waveform": MLFeatureValue(multiArray: waveform)]
            )
            let preprocOutput = try preproc.prediction(from: preprocInput)
            guard let features = preprocOutput.featureValue(for: "features")?.multiArrayValue,
                  features.shape.count == 3,
                  features.shape[1].intValue > 0
            else {
                logger.error("SenseVoicePreprocessor warmup prediction returned invalid features")
                return .failed
            }

            let validFrames = min(warmupBucket, features.shape[1].intValue)
            let speech = try copyFeaturesToPaddedSpeechBucket(
                features: features,
                frameOffset: 0,
                validFrames: validFrames,
                bucketFrames: warmupBucket,
                featureDim: senseVoiceFeatureDim
            )
            let encoderInput = try MLDictionaryFeatureProvider(dictionary: [
                "speech": MLFeatureValue(multiArray: speech),
                "speech_lengths": MLFeatureValue(multiArray: try makeInt32ScalarMultiArray(Int32(validFrames))),
                "language": MLFeatureValue(multiArray: try makeInt32ScalarMultiArray(senseVoiceLanguageAutoID)),
                "textnorm": MLFeatureValue(multiArray: try makeInt32ScalarMultiArray(senseVoiceTextNormWithITNID))
            ])
            let encoderOutput = try encoder.prediction(from: encoderInput)
            guard let logits = encoderOutput.featureValue(for: "ctc_logits")?.multiArrayValue else {
                logger.error("SenseVoiceSmall_int8 bucket-\(warmupBucket, privacy: .public) warmup returned no ctc_logits")
                return .failed
            }

            var scratchRow = [Float](repeating: 0.0, count: vocab.count)
            switch argmaxSenseVoiceLogits(
                logits: logits,
                validFrames: validFrames + senseVoiceQueryTokenFrames,
                vocabularyCount: vocab.count,
                scratchRow: &scratchRow
            ) {
            case .ok:
                return .ready(
                    SenseVoiceCoreMLPipeline(
                        directory: dir,
                        preprocessor: preproc,
                        encoderInt8: encoder,
                        vocabulary: vocab,
                        encoderBuckets: buckets
                    )
                )
            case .nanOrInfiniteDetected:
                return .nanDetected
            case .invalidShape:
                return .failed
            }
        } catch {
            logger.error("Failed loading CoreML ANE SenseVoiceSmall pipeline: \(error.localizedDescription, privacy: .public)")
            return .failed
        }
    }

    private static func loadAndSelfTestUnifiedSileroVAD(
        at url: URL,
        computeUnits: MLComputeUnits,
        logger: Logger
    ) -> MLModel? {
        let config = MLModelConfiguration()
        config.computeUnits = computeUnits
        guard let model = try? MLModel(contentsOf: url, configuration: config),
              model.modelDescription.inputDescriptionsByName["audio_input"] != nil,
              let audioInput = try? makeZeroed2DFloat32Array(cols: sileroVADUnifiedInputSamples),
              var hidden = try? makeZeroed2DFloat32Array(cols: sileroVADStateDim),
              var cell = try? makeZeroed2DFloat32Array(cols: sileroVADStateDim)
        else {
            logger.warning("Failed loading \(sileroVADUnifiedBundleName, privacy: .public); using fallback VAD")
            return nil
        }

        for windowIndex in 0..<2 {
            guard let provider = try? MLDictionaryFeatureProvider(dictionary: [
                "audio_input": MLFeatureValue(multiArray: audioInput),
                "hidden_state": MLFeatureValue(multiArray: hidden),
                "cell_state": MLFeatureValue(multiArray: cell)
            ]),
            let out = try? model.prediction(from: provider),
            let vadOut = out.featureValue(for: "vad_output")?.multiArrayValue,
            vadOut.count > 0,
            let nextHidden = out.featureValue(for: "new_hidden_state")?.multiArrayValue,
            let nextCell = out.featureValue(for: "new_cell_state")?.multiArrayValue
            else {
                logger.warning("Unified Silero VAD load-time self-test failed on window \(windowIndex, privacy: .public)")
                return nil
            }
            let rawUnion = vadOut[0].floatValue
            let calibrated = calibrateUnifiedSileroVADProbability(rawUnion)
            guard rawUnion.isFinite, rawUnion >= 0.0, rawUnion <= 1.0, calibrated < sileroVADSelfTestMaxSilenceProb else {
                logger.warning("Unified Silero VAD failed silence self-test (raw=\(rawUnion, privacy: .public), calibrated=\(calibrated, privacy: .public))")
                return nil
            }
            hidden = nextHidden
            cell = nextCell
        }

        return model
    }

    private static func makeZeroed2DFloat32Array(cols: Int) throws -> MLMultiArray {
        let array = try MLMultiArray(shape: [1, NSNumber(value: cols)], dataType: .float32)
        zero2DFloat32Array(array)
        return array
    }

    private static func zero2DFloat32Array(_ array: MLMultiArray) {
        guard array.shape.count == 2 else { return }
        let cols = array.shape[1].intValue
        guard cols > 0 else { return }
        let s1 = array.strides[1].intValue
        let ptr = array.dataPointer.assumingMemoryBound(to: Float.self)
        if s1 == 1 {
            memset(ptr, 0, cols * MemoryLayout<Float>.size)
        } else {
            for idx in 0..<cols {
                ptr[idx * s1] = 0.0
            }
        }
    }

    private func transcribeSenseVoiceCoreMLUtteranceLocked(
        pipeline: SenseVoiceCoreMLPipeline,
        samples: [Float]
    ) -> SenseVoiceCoreMLInferenceOutcome {
        guard !samples.isEmpty else {
            return .decoded("")
        }
        var chunks: [String] = []
        var offset = 0
        while offset < samples.count {
            let end = min(offset + Self.senseVoiceMaxWaveformSamples, samples.count)
            let slice = samples[offset..<end]
            switch runSenseVoiceCoreMLWindowLocked(pipeline: pipeline, samples: slice) {
            case .decoded(let piece):
                if !piece.isEmpty {
                    chunks.append(piece)
                }
            case .nanDetected:
                return .nanDetected
            case .failed:
                return .failed
            }
            offset = end
        }
        return .decoded(Self.joinTranscriptChunks(chunks))
    }

    private static func samplesHaveSpeechEnergy<S: RandomAccessCollection>(
        _ samples: S
    ) -> Bool where S.Element == Float, S.Index == Int {
        guard !samples.isEmpty else { return false }
        let thresholdSq = senseVoiceMinSpeechRMSGate * senseVoiceMinSpeechRMSGate
        let frameSize = sileroVADWindowSamples
        let contiguous = Array(samples)
        return contiguous.withUnsafeBufferPointer { buf -> Bool in
            guard let base = buf.baseAddress else { return false }
            var offset = 0
            while offset < buf.count {
                let len = min(frameSize, buf.count - offset)
                var meanSq: Float = 0.0
                vDSP_measqv(base.advanced(by: offset), 1, &meanSq, vDSP_Length(len))
                if meanSq.isFinite && meanSq >= thresholdSq {
                    return true
                }
                offset += len
            }
            return false
        }
    }

    private func runSenseVoiceCoreMLWindowLocked<S: RandomAccessCollection>(
        pipeline: SenseVoiceCoreMLPipeline,
        samples: S
    ) -> SenseVoiceCoreMLInferenceOutcome where S.Element == Float, S.Index == Int {
        guard !samples.isEmpty, Self.samplesHaveSpeechEnergy(samples) else {
            return .decoded("")
        }
        let waveform: MLMultiArray
        do {
            waveform = try Self.makeScaledPreprocessorWaveform(samples16k: samples)
        } catch {
            logger.error("Failed allocating SenseVoice preprocessor waveform: \(error.localizedDescription, privacy: .public)")
            return .failed
        }

        guard let preprocInput = try? MLDictionaryFeatureProvider(
            dictionary: ["waveform": MLFeatureValue(multiArray: waveform)]
        ),
        let preprocOutput = try? pipeline.preprocessor.prediction(from: preprocInput),
        let features = preprocOutput.featureValue(for: "features")?.multiArrayValue,
        features.shape.count == 3
        else {
            logger.error("SenseVoicePreprocessor.mlmodelc prediction failed")
            return .failed
        }

        let totalLFRFrames = features.shape[1].intValue
        guard totalLFRFrames > 0 else {
            return .decoded("")
        }

        let buckets = pipeline.encoderBuckets
        let maxBucket = buckets.last ?? Self.senseVoiceMaxANEBucketFrames
        var decodedSegments: [String] = []
        var frameOffset = 0

        while frameOffset < totalLFRFrames {
            let sliceFrames = min(maxBucket, totalLFRFrames - frameOffset)
            let bucket = buckets.first(where: { $0 >= sliceFrames }) ?? maxBucket

            guard let speech = try? Self.copyFeaturesToPaddedSpeechBucket(
                features: features,
                frameOffset: frameOffset,
                validFrames: sliceFrames,
                bucketFrames: bucket,
                featureDim: Self.senseVoiceFeatureDim
            ),
            let speechLengths = try? Self.makeInt32ScalarMultiArray(Int32(sliceFrames)),
            let language = try? Self.makeInt32ScalarMultiArray(Self.senseVoiceLanguageAutoID),
            let textnorm = try? Self.makeInt32ScalarMultiArray(Self.senseVoiceTextNormWithITNID),
            let encoderInput = try? MLDictionaryFeatureProvider(dictionary: [
                "speech": MLFeatureValue(multiArray: speech),
                "speech_lengths": MLFeatureValue(multiArray: speechLengths),
                "language": MLFeatureValue(multiArray: language),
                "textnorm": MLFeatureValue(multiArray: textnorm)
            ]),
            let encoderOutput = try? pipeline.encoderInt8.prediction(from: encoderInput),
            let logits = encoderOutput.featureValue(for: "ctc_logits")?.multiArrayValue
            else {
                logger.error("SenseVoiceSmall_int8.mlmodelc prediction failed (bucket=\(bucket, privacy: .public), frames=\(sliceFrames, privacy: .public))")
                return .failed
            }

            let validLogitFrames = sliceFrames + Self.senseVoiceQueryTokenFrames
            switch Self.argmaxSenseVoiceLogits(
                logits: logits,
                validFrames: validLogitFrames,
                vocabularyCount: pipeline.vocabulary.count,
                scratchRow: &logitsFP32ScratchRow
            ) {
            case .ok(let frameTokenIDs):
                let segmentText = Self.decodeSenseVoiceCTCTokenIDs(
                    frameTokenIDs,
                    vocabulary: pipeline.vocabulary
                )
                if !segmentText.isEmpty {
                    decodedSegments.append(segmentText)
                }
            case .nanOrInfiniteDetected:
                return .nanDetected
            case .invalidShape:
                return .failed
            }

            frameOffset += sliceFrames
        }

        return .decoded(Self.joinTranscriptChunks(decodedSegments))
    }

    private static func makeInt32ScalarMultiArray(_ value: Int32) throws -> MLMultiArray {
        let array = try MLMultiArray(shape: [1], dataType: .int32)
        array.dataPointer.assumingMemoryBound(to: Int32.self)[0] = value
        return array
    }

    private func replayAccumulatedPCMToMultilingualASRLocked(handle: OpaquePointer) {
        guard !accumulatedSegmentPCM.isEmpty else { return }
        _ = vf_multilingual_asr_reset(handle)
        let partial = accumulatedSegmentPCM.withUnsafeBufferPointer { buf in
            pushToMultilingualASRLocked(handle: handle, pcm: buf, sampleRateHz: 16_000)
        }
        if !partial.isEmpty {
            latestPartialText = partial
        }
    }

    private func ensureMultilingualASRLocked(forceNcnn: Bool = false) -> OpaquePointer? {
        if !forceNcnn {
            guard speechOverride == nil, senseVoicePipeline == nil, !hasLegacyCustomCoreMLASRLocked() else {
                return nil
            }
        } else {
            guard speechOverride == nil else {
                return nil
            }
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
        publishRuntimeStatusLocked(.ncnnSIMD)
        logger.info("Initialized local ncnn SIMD SenseVoiceSmall + Bilingual Zipformer + Silero VAD engine")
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

    private func hasLegacyCustomCoreMLASRLocked() -> Bool {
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
        vadAudioInput4160 = nil
        vadHiddenState = nil
        vadCellState = nil
        vadLoadProbedOnce = false
        resetStatefulVADLocked()
        senseVoicePipeline = nil
        streamingASRModels.removeAll()
        finalASRModels.removeAll()
        editTaggerModels.removeAll()
        polishSLMModels.removeAll()
        if #available(macOS 15.0, *) {
            _ = qwenStateBox.withLock { stateMap -> [CoreMLQwenANEEngine] in
                let oldEngines = stateMap.values.compactMap(\.engine)
                stateMap.removeAll()
                return oldEngines
            }
        }
        pingPongPools.removeAll()
        warmupPhaseBox.withLock { $0 = .notStarted }
        if let handle = multilingualASRHandle {
            vf_multilingual_asr_destroy(handle)
            multilingualASRHandle = nil
        }
        debugEvalNcnnLock.lock()
        if let evalHandle = debugEvalMultilingualHandle {
            vf_multilingual_asr_destroy(evalHandle)
            debugEvalMultilingualHandle = nil
            debugEvalMultilingualDirPath = nil
        }
        debugEvalNcnnLock.unlock()
        if #available(macOS 15.0, *), let store = stateStoreBox as? StatefulANESnapshotStore {
            store.streamingState = nil
            store.frozenPromptStates.removeAll()
        }
        evictedCountUnderPressure &+= 1
        logger.notice("Evicted CoreML ANE clean model pages on OS memory pressure (\(reason, privacy: .public))")
    }

    private func resetStatefulVADLocked() {
        vadContext64 = [Float](repeating: 0.0, count: Self.sileroVADContextSamples)
        vadPending4096.removeAll(keepingCapacity: true)
        if let hidden = vadHiddenState {
            Self.zero2DFloat32Array(hidden)
        }
        if let cell = vadCellState {
            Self.zero2DFloat32Array(cell)
        }
        lastCoreMLVADFrameProb = 0.0
        hasEvaluatedCoreMLVADWindow = false
    }

    private func appendPendingSamplesDuringWarmupLocked(_ samples16k: [Float]) {
        vadPending4096.append(contentsOf: samples16k)
        if vadPending4096.count > Self.sileroVADChunkSamples {
            let overflow = vadPending4096.count - Self.sileroVADChunkSamples
            if overflow >= Self.sileroVADContextSamples {
                vadContext64 = Array(vadPending4096[(overflow - Self.sileroVADContextSamples)..<overflow])
            } else {
                let keepFromPrev = Self.sileroVADContextSamples - overflow
                vadContext64 = Array(vadContext64.suffix(keepFromPrev)) + Array(vadPending4096.prefix(overflow))
            }
            vadPending4096.removeFirst(overflow)
        }
    }

    private func loadCompiledModelLocked(
        named bundleName: String,
        computeUnits: MLComputeUnits? = nil
    ) -> MLModel? {
        let dir = activeModelDirectoryLocked()
        let url = dir.appendingPathComponent(bundleName, isDirectory: true)
        guard FileManager.default.fileExists(atPath: url.path) else {
            return nil
        }
        let config = hardwareProfile.makeModelConfiguration()
        if let computeUnits {
            config.computeUnits = computeUnits
        }
        do {
            return try MLModel(contentsOf: url, configuration: config)
        } catch {
            logger.error("Failed loading CoreML bundle \(bundleName, privacy: .public): \(error.localizedDescription, privacy: .public)")
            return nil
        }
    }

    private func tryLoadVADLocked() {
        vadLoadProbedOnce = true
        guard vadModel == nil, !vadCoreMLDisabled else { return }
        let dir = activeModelDirectoryLocked()
        let unifiedURL = dir.appendingPathComponent(Self.sileroVADUnifiedBundleName, isDirectory: true)
        if FileManager.default.fileExists(atPath: unifiedURL.path) {
            let units: MLComputeUnits = Self.hostHasNeuralEngineComputeDevice ? .cpuAndNeuralEngine : .cpuOnly
            if let verified = Self.loadAndSelfTestUnifiedSileroVAD(
                at: unifiedURL,
                computeUnits: units,
                logger: logger
            ) {
                vadModel = verified
                return
            }
            vadCoreMLDisabled = true
            return
        }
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

    private func runCoreMLVADLocked(
        model: MLModel,
        samples16k: [Float],
        rawPCM: UnsafeBufferPointer<Float>,
        sampleRateHz: UInt32,
        isBelowSilenceGate: Bool
    ) -> Float? {
        if model.modelDescription.inputDescriptionsByName["audio_input"] != nil {
            vadPending4096.append(contentsOf: samples16k)

            while vadPending4096.count >= Self.sileroVADChunkSamples {
                let audioArray: MLMultiArray
                if let cached = vadAudioInput4160 {
                    audioArray = cached
                } else if let allocated = try? Self.makeZeroed2DFloat32Array(cols: Self.sileroVADUnifiedInputSamples) {
                    vadAudioInput4160 = allocated
                    audioArray = allocated
                } else {
                    return nil
                }

                let hiddenArray: MLMultiArray
                if let cached = vadHiddenState {
                    hiddenArray = cached
                } else if let allocated = try? Self.makeZeroed2DFloat32Array(cols: Self.sileroVADStateDim) {
                    vadHiddenState = allocated
                    hiddenArray = allocated
                } else {
                    return nil
                }

                let cellArray: MLMultiArray
                if let cached = vadCellState {
                    cellArray = cached
                } else if let allocated = try? Self.makeZeroed2DFloat32Array(cols: Self.sileroVADStateDim) {
                    vadCellState = allocated
                    cellArray = allocated
                } else {
                    return nil
                }

                let stride1 = audioArray.strides[1].intValue
                let dst = audioArray.dataPointer.assumingMemoryBound(to: Float.self)
                if stride1 == 1 {
                    vadContext64.withUnsafeBufferPointer { ctxBuf in
                        if let ctxBase = ctxBuf.baseAddress {
                            memcpy(dst, ctxBase, Self.sileroVADContextSamples * MemoryLayout<Float>.size)
                        }
                    }
                    vadPending4096.withUnsafeBufferPointer { pendBuf in
                        if let pendBase = pendBuf.baseAddress {
                            memcpy(
                                dst.advanced(by: Self.sileroVADContextSamples),
                                pendBase,
                                Self.sileroVADChunkSamples * MemoryLayout<Float>.size
                            )
                        }
                    }
                } else {
                    for idx in 0..<Self.sileroVADContextSamples {
                        dst[idx * stride1] = vadContext64[idx]
                    }
                    for idx in 0..<Self.sileroVADChunkSamples {
                        dst[(Self.sileroVADContextSamples + idx) * stride1] = vadPending4096[idx]
                    }
                }

                let tailStart = Self.sileroVADChunkSamples - Self.sileroVADContextSamples
                vadContext64 = Array(vadPending4096[tailStart..<Self.sileroVADChunkSamples])
                vadPending4096.removeFirst(Self.sileroVADChunkSamples)

                guard let provider = try? MLDictionaryFeatureProvider(dictionary: [
                    "audio_input": MLFeatureValue(multiArray: audioArray),
                    "hidden_state": MLFeatureValue(multiArray: hiddenArray),
                    "cell_state": MLFeatureValue(multiArray: cellArray)
                ]),
                let out = try? model.prediction(from: provider),
                let probArray = out.featureValue(for: "vad_output")?.multiArrayValue,
                probArray.count > 0,
                let nextHidden = out.featureValue(for: "new_hidden_state")?.multiArrayValue,
                let nextCell = out.featureValue(for: "new_cell_state")?.multiArrayValue
                else {
                    vadModel = nil
                    vadAudioInput4160 = nil
                    vadHiddenState = nil
                    vadCellState = nil
                    vadCoreMLDisabled = true
                    logger.warning("Unified Silero VAD prediction failed; switching to fallback VAD")
                    return nil
                }

                let rawUnionProb = probArray[0].floatValue
                guard rawUnionProb.isFinite else {
                    vadModel = nil
                    vadAudioInput4160 = nil
                    vadHiddenState = nil
                    vadCellState = nil
                    vadCoreMLDisabled = true
                    logger.warning("Unified Silero VAD returned non-finite probability; switching to fallback VAD")
                    return nil
                }

                vadHiddenState = nextHidden
                vadCellState = nextCell
                lastCoreMLVADFrameProb = Self.calibrateUnifiedSileroVADProbability(rawUnionProb)
                hasEvaluatedCoreMLVADWindow = true
            }

            if isBelowSilenceGate {
                return 0.0
            }
            if hasEvaluatedCoreMLVADWindow {
                if !vadPending4096.isEmpty {
                    let spectralProb = computeSpectralEnergyVADLocked(pcm: rawPCM, sampleRateHz: sampleRateHz)
                    if spectralProb >= 0.58 {
                        return max(lastCoreMLVADFrameProb, spectralProb)
                    }
                }
                return lastCoreMLVADFrameProb
            }
            return computeSpectralEnergyVADLocked(pcm: rawPCM, sampleRateHz: sampleRateHz)
        }

        if isBelowSilenceGate {
            return 0.0
        }
        guard let slot = try? acquireDMASlotLocked(channels: 1, logicalSequence: rawPCM.count) else {
            return nil
        }
        try? slot.writeChannelMajorFP16(activeSequence: rawPCM.count) { _, seq in
            rawPCM[seq]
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
        let prob = probVal[0].floatValue
        return prob.isFinite ? prob : nil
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
        adaptiveNoiseFloorDB = min(-42.0, max(-68.0, adaptiveNoiseFloorDB))

        let snrDB = dbFS - adaptiveNoiseFloorDB
        let _ = sampleRateHz
        let logistic = 1.0 / (1.0 + expf(-(snrDB - 6.5) * 0.55))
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

    private func refreshRuntimeStatusForOverride(_ overrideRaw: UInt32) {
        switch overrideRaw {
        case 2, 3, 5, 6:
            publishRuntimeStatusLocked(.ncnnSIMD)
        case 4:
            publishRuntimeStatusLocked(.speechFrameworkFallback)
        default:
            #if arch(arm64)
            if speechOverride == nil,
               !isCoreMLANEUnavailableOnHost,
               Self.hostHasNeuralEngineComputeDevice
            {
                let phase = warmupPhaseBox.withLock { $0 }
                if phase == .warmingUp {
                    publishRuntimeStatusLocked(.warmingUpCoreMLANE)
                } else if Self.hasCompleteSenseVoiceCoreMLBundle(at: modelDirectory) {
                    publishRuntimeStatusLocked(.coremlANE)
                } else if ncnnModelsDirectory != nil {
                    publishRuntimeStatusLocked(.ncnnSIMD)
                }
            } else {
                publishRuntimeStatusLocked(.ncnnSIMD)
            }
            #else
            publishRuntimeStatusLocked(.ncnnSIMD)
            #endif
        }
    }

    private func appendDebugInFlightSamples(_ normalized: [Float]) {
        guard !normalized.isEmpty else { return }
        debugStateBox.withLock { state in
            guard !state.suppressCaptureForSecureField else { return }
            let maxSamples = Self.senseVoiceMaxWaveformSamples
            if state.inFlightPipelinePCM.count + normalized.count > maxSamples {
                let overflow = (state.inFlightPipelinePCM.count + normalized.count) - maxSamples
                if overflow >= state.inFlightPipelinePCM.count {
                    state.inFlightPipelinePCM.removeAll(keepingCapacity: true)
                } else {
                    state.inFlightPipelinePCM.removeFirst(overflow)
                }
            }
            state.inFlightPipelinePCM.append(contentsOf: normalized)
        }
    }

    private func sealDebugInFlightUtterance(
        rawTranscript: String,
        asrBackendUsed: String,
        asrLatencyMs: Double
    ) {
        debugStateBox.withLock { state in
            state.asrBackendUsed = asrBackendUsed
            state.asrLatencyMs = asrLatencyMs
            state.polishEngineUsed = "Pending"
            state.polishLatencyMs = 0.0
            state.qwenOutputText = nil
            if state.suppressCaptureForSecureField {
                state.inFlightPipelinePCM.removeAll(keepingCapacity: false)
                state.lastSealedPipelinePCM.removeAll(keepingCapacity: false)
                state.lastSealedRawTranscript = ""
            } else {
                state.lastSealedPipelinePCM = state.inFlightPipelinePCM
                state.inFlightPipelinePCM.removeAll(keepingCapacity: true)
                state.lastSealedRawTranscript = rawTranscript
            }
        }
    }

    private func recordPolishDiagnostics(
        engine: String,
        latencyMs: Double,
        qwenOutput: String?
    ) {
        debugStateBox.withLock { state in
            state.polishEngineUsed = engine
            state.polishLatencyMs = latencyMs
            state.qwenOutputText = state.suppressCaptureForSecureField ? nil : qwenOutput
        }
    }

    private static func ncnnASRBackendLabel(forChoiceRaw raw: UInt32) -> String {
        switch raw {
        case 3:
            return "ncnn · Streaming Zipformer Bilingual"
        case 5:
            return "ncnn · Qwen3-ASR-0.6B-INT8"
        case 6:
            return "ncnn · Qwen3-ASR-1.7B-INT8"
        default:
            return "ncnn · SenseVoiceSmall-INT8"
        }
    }

    private static func ncnnSLMBackendLabel(
        forBackendRaw raw: UInt32,
        modelsDirectory: URL? = nil
    ) -> String {
        switch raw {
        case 4:
            return "ncnn CPU · Qwen3.5-2B-INT8"
        case 5:
            return "ncnn CPU · Qwen3.5-4B-INT8"
        case 0:
            if let dir = modelsDirectory {
                if hasCompleteNcnnSlmBundle(at: dir, subdir: "qwen3.5-4b-int8") {
                    return "ncnn CPU · Qwen3.5-4B-INT8"
                }
                if hasCompleteNcnnSlmBundle(at: dir, subdir: "qwen3.5-2b-int8") {
                    return "ncnn CPU · Qwen3.5-2B-INT8"
                }
            }
            return "ncnn CPU · Qwen3-0.6B-INT8"
        default:
            return "ncnn CPU · Qwen3-0.6B-INT8"
        }
    }

    private static func asrBackendLabel(forOverrideRaw raw: UInt32, isMockOverride: Bool) -> String {
        let base: String
        switch raw {
        case 1:
            base = "CoreML ANE · SenseVoiceSmall-INT8"
        case 2:
            base = "ncnn · SenseVoiceSmall-INT8"
        case 3:
            base = "ncnn · Streaming Zipformer Bilingual"
        case 4:
            base = "Apple On-Device Speech"
        case 5:
            base = "ncnn · Qwen3-ASR-0.6B-INT8"
        case 6:
            base = "ncnn · Qwen3-ASR-1.7B-INT8"
        default:
            base = "Auto · CoreML ANE SenseVoiceSmall-INT8"
        }
        return isMockOverride ? "\(base) (Test Override)" : base
    }

    private func tryLoadSenseVoicePipelineOnDemandLocked() {
        #if arch(arm64)
        guard senseVoicePipeline == nil,
              !coremlANEUnavailableOnHost,
              Self.hostHasNeuralEngineComputeDevice
        else {
            return
        }
        let dir = activeModelDirectoryLocked()
        guard Self.hasCompleteSenseVoiceCoreMLBundle(at: dir) else {
            return
        }
        switch Self.loadAndVerifySenseVoiceCoreMLPipeline(at: dir, logger: logger) {
        case .ready(let pipeline):
            senseVoicePipeline = pipeline
            publishRuntimeStatusLocked(.coremlANE)
        case .nanDetected:
            markCoreMLANEUnavailableLocked(reason: "SenseVoiceSmall_int8 on-demand load produced NaN")
        case .failed:
            break
        }
        #endif
    }

    private func finalizeNcnnHandleForChoiceLocked(
        handle: OpaquePointer,
        choiceRaw: UInt32,
        fallbackPartial: String
    ) -> String {
        if choiceRaw == 3 {
            let activeChoice = vf_multilingual_asr_get_model_choice(handle)
            if activeChoice == 3 {
                let finalized = finalizeMultilingualASRLocked(handle: handle)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                return finalized.isEmpty ? fallbackPartial : finalized
            }
            let tailSilence = [Float](repeating: 0.0, count: 4_800)
            let tailPartial = tailSilence.withUnsafeBufferPointer { buf in
                pushToMultilingualASRLocked(handle: handle, pcm: buf, sampleRateHz: 16_000)
            }.trimmingCharacters(in: .whitespacesAndNewlines)
            if !tailPartial.isEmpty {
                _ = vf_multilingual_asr_reset(handle)
                return tailPartial
            }
            if !fallbackPartial.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                _ = vf_multilingual_asr_reset(handle)
                return fallbackPartial.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            let fallbackFinal = finalizeMultilingualASRLocked(handle: handle)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return fallbackFinal
        }

        let recognized = finalizeMultilingualASRLocked(handle: handle)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return recognized.isEmpty ? fallbackPartial : recognized
    }

    private func finalizeViaAppleSpeechLocked() -> String? {
        if let session = activeSpeechSession {
            publishRuntimeStatusLocked(.speechFrameworkFallback)
            activeSpeechSession = nil
            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            session.request.endAudio()
            session.hypothesisBox.waitForCompletion(timeoutMillis: 700)
            let recognized = session.hypothesisBox.currentText().trimmingCharacters(in: .whitespacesAndNewlines)
            session.task.cancel()
            let resolved = recognized.isEmpty ? latestPartialText : recognized
            latestPartialText = resolved
            logger.debug("On-Device Speech.framework utterance completed (transcript=\(resolved, privacy: .private))")
            return resolved
        }

        if !accumulatedSegmentPCM.isEmpty,
           SFSpeechRecognizer.authorizationStatus() == .authorized,
           let recognizer = resolveOnDeviceRecognizerLocked(),
           let format = Self.pcm16kMonoFormat,
           let pcmBuffer = AVAudioPCMBuffer(
               pcmFormat: format,
               frameCapacity: AVAudioFrameCount(accumulatedSegmentPCM.count)
           ),
           let channel0 = pcmBuffer.floatChannelData?[0]
        {
            publishRuntimeStatusLocked(.speechFrameworkFallback)
            let count = accumulatedSegmentPCM.count
            pcmBuffer.frameLength = AVAudioFrameCount(count)
            accumulatedSegmentPCM.withUnsafeBufferPointer { src in
                if let base = src.baseAddress {
                    channel0.update(from: base, count: count)
                }
            }
            accumulatedSegmentPCM.removeAll(keepingCapacity: true)
            let request = SFSpeechAudioBufferRecognitionRequest()
            request.shouldReportPartialResults = false
            request.requiresOnDeviceRecognition = recognizer.supportsOnDeviceRecognition
            request.taskHint = .dictation
            let box = OnDeviceSpeechHypothesisBox()
            let task = recognizer.recognitionTask(with: request) { result, error in
                if let result {
                    box.update(transcript: result.bestTranscription.formattedString, isFinal: result.isFinal)
                }
                if error != nil {
                    box.markFinished()
                }
            }
            request.append(pcmBuffer)
            request.endAudio()
            box.waitForCompletion(timeoutMillis: 900)
            let recognized = box.currentText().trimmingCharacters(in: .whitespacesAndNewlines)
            task.cancel()
            let resolved = recognized.isEmpty ? latestPartialText : recognized
            latestPartialText = resolved
            return resolved
        }

        return nil
    }

    private func evaluateIsolatedASRForDebug(
        samples16k: [Float],
        asrModelRaw: UInt32
    ) -> (transcript: String, backendUsed: String) {
        guard !samples16k.isEmpty else {
            return ("", "Empty Audio")
        }
        if let override = speechOverride {
            let partial = override.onPushPCM(samples16k).trimmingCharacters(in: .whitespacesAndNewlines)
            let finalized = override.onFinalizeUtterance().trimmingCharacters(in: .whitespacesAndNewlines)
            return (
                finalized.isEmpty ? partial : finalized,
                Self.asrBackendLabel(forOverrideRaw: asrModelRaw, isMockOverride: true)
            )
        }

        if asrModelRaw == 0 || asrModelRaw == 1 {
            let pipeline: SenseVoiceCoreMLPipeline? = aneSerialQueue.sync {
                if senseVoicePipeline == nil && !coremlANEUnavailableOnHost {
                    tryLoadSenseVoicePipelineOnDemandLocked()
                }
                return senseVoicePipeline
            }
            if let pipeline {
                if let decoded = Self.transcribeSenseVoiceCoreMLIsolated(
                    pipeline: pipeline,
                    samples: samples16k,
                    logger: logger
                ) {
                    return (decoded, "CoreML ANE · SenseVoiceSmall-INT8")
                }
            }
            if asrModelRaw == 1 {
                if let ncnnTx = evaluateIsolatedNcnnASR(samples16k: samples16k, choiceRaw: 2) {
                    return (ncnnTx, "ncnn · SenseVoiceSmall-INT8 (CoreML Fallback)")
                }
                if let appleTx = evaluateIsolatedAppleSpeech(samples16k: samples16k) {
                    return (appleTx, "Apple On-Device Speech (CoreML Fallback)")
                }
                return ("", "CoreML ANE Unavailable")
            }
        }

        if asrModelRaw == 2 || asrModelRaw == 3 || asrModelRaw == 5 || asrModelRaw == 6 || asrModelRaw == 0 {
            let targetChoice: UInt32
            switch asrModelRaw {
            case 3, 5, 6:
                targetChoice = asrModelRaw
            default:
                targetChoice = 2
            }
            if let ncnnTx = evaluateIsolatedNcnnASR(samples16k: samples16k, choiceRaw: targetChoice) {
                return (ncnnTx, Self.ncnnASRBackendLabel(forChoiceRaw: targetChoice))
            }
            if asrModelRaw == 5 || asrModelRaw == 6 {
                return ("", "\(Self.ncnnASRBackendLabel(forChoiceRaw: targetChoice)) Not Installed")
            }
            if asrModelRaw == 2 || asrModelRaw == 3 {
                return ("", "ncnn Models Not Installed")
            }
        }

        if let appleTx = evaluateIsolatedAppleSpeech(samples16k: samples16k) {
            return (appleTx, "Apple On-Device Speech")
        }
        return ("", "Apple On-Device Speech Unavailable")
    }

    private func evaluateIsolatedNcnnASR(
        samples16k: [Float],
        choiceRaw: UInt32
    ) -> String? {
        debugEvalNcnnLock.lock()
        defer { debugEvalNcnnLock.unlock() }

        let resolvedDirPath = ncnnModelsDirectory?.path
        if debugEvalMultilingualHandle != nil && debugEvalMultilingualDirPath != resolvedDirPath {
            if let old = debugEvalMultilingualHandle {
                vf_multilingual_asr_destroy(old)
            }
            debugEvalMultilingualHandle = nil
            debugEvalMultilingualDirPath = nil
        }

        if debugEvalMultilingualHandle == nil {
            var created: OpaquePointer?
            let rc: Int32
            if let path = resolvedDirPath, !path.isEmpty {
                rc = path.withCString { cPath in
                    vf_multilingual_asr_create(cPath, &created)
                }
            } else {
                rc = vf_multilingual_asr_create(nil, &created)
            }
            guard rc == Int32(VF_OK.rawValue), let valid = created else {
                vf_clear_last_error()
                return nil
            }
            debugEvalMultilingualHandle = valid
            debugEvalMultilingualDirPath = resolvedDirPath
        }

        guard let handle = debugEvalMultilingualHandle else {
            return nil
        }
        let hotwords = aneSerialQueue.sync { cachedHotwordsJSON }
        if !hotwords.isEmpty {
            applyHotwordsLocked(handle: handle, json: hotwords)
        }
        _ = vf_multilingual_asr_reset(handle)
        let setRc = vf_multilingual_asr_set_model_choice(handle, choiceRaw)
        guard setRc == Int32(VF_OK.rawValue) else {
            vf_clear_last_error()
            return nil
        }

        var latestPartial = ""
        let step = 4_800
        var offset = 0
        while offset < samples16k.count {
            let end = min(offset + step, samples16k.count)
            let slice = Array(samples16k[offset..<end])
            let partial = slice.withUnsafeBufferPointer { buf in
                pushToMultilingualASRLocked(handle: handle, pcm: buf, sampleRateHz: 16_000)
            }
            if !partial.isEmpty {
                latestPartial = partial
            }
            offset = end
        }

        return finalizeNcnnHandleForChoiceLocked(
            handle: handle,
            choiceRaw: choiceRaw,
            fallbackPartial: latestPartial
        )
    }

    private func evaluateIsolatedAppleSpeech(samples16k: [Float]) -> String? {
        guard !samples16k.isEmpty,
              SFSpeechRecognizer.authorizationStatus() == .authorized
        else {
            return nil
        }
        let recognizer: SFSpeechRecognizer? = aneSerialQueue.sync {
            resolveOnDeviceRecognizerLocked()
        }
        guard let recognizer,
              let format = Self.pcm16kMonoFormat,
              let pcmBuffer = AVAudioPCMBuffer(
                  pcmFormat: format,
                  frameCapacity: AVAudioFrameCount(samples16k.count)
              ),
              let channel0 = pcmBuffer.floatChannelData?[0]
        else {
            return nil
        }
        pcmBuffer.frameLength = AVAudioFrameCount(samples16k.count)
        samples16k.withUnsafeBufferPointer { src in
            if let base = src.baseAddress {
                channel0.update(from: base, count: samples16k.count)
            }
        }

        let request = SFSpeechAudioBufferRecognitionRequest()
        request.shouldReportPartialResults = false
        request.requiresOnDeviceRecognition = recognizer.supportsOnDeviceRecognition
        request.taskHint = .dictation

        let box = OnDeviceSpeechHypothesisBox()
        let task = recognizer.recognitionTask(with: request) { result, error in
            if let result {
                box.update(transcript: result.bestTranscription.formattedString, isFinal: result.isFinal)
            }
            if error != nil {
                box.markFinished()
            }
        }
        request.append(pcmBuffer)
        request.endAudio()
        box.waitForCompletion(timeoutMillis: 1_200)
        let recognized = box.currentText().trimmingCharacters(in: .whitespacesAndNewlines)
        task.cancel()
        return recognized
    }

    private static func transcribeSenseVoiceCoreMLIsolated(
        pipeline: SenseVoiceCoreMLPipeline,
        samples: [Float],
        logger: Logger
    ) -> String? {
        guard !samples.isEmpty else { return "" }
        var scratchRow = [Float](repeating: 0.0, count: max(25_056, pipeline.vocabulary.count))
        var chunks: [String] = []
        var offset = 0

        while offset < samples.count {
            let end = min(offset + senseVoiceMaxWaveformSamples, samples.count)
            let window = samples[offset..<end]
            offset = end
            guard samplesHaveSpeechEnergy(window) else { continue }

            guard let waveform = try? makeScaledPreprocessorWaveform(samples16k: window),
                  let preprocInput = try? MLDictionaryFeatureProvider(
                      dictionary: ["waveform": MLFeatureValue(multiArray: waveform)]
                  ),
                  let preprocOutput = try? pipeline.preprocessor.prediction(from: preprocInput),
                  let features = preprocOutput.featureValue(for: "features")?.multiArrayValue,
                  features.shape.count == 3
            else {
                logger.error("Isolated SenseVoicePreprocessor prediction failed")
                return nil
            }

            let totalFrames = features.shape[1].intValue
            guard totalFrames > 0 else { continue }
            let buckets = pipeline.encoderBuckets
            let maxBucket = buckets.last ?? senseVoiceMaxANEBucketFrames
            var frameOffset = 0

            while frameOffset < totalFrames {
                let sliceFrames = min(maxBucket, totalFrames - frameOffset)
                let bucket = buckets.first(where: { $0 >= sliceFrames }) ?? maxBucket
                guard let speech = try? copyFeaturesToPaddedSpeechBucket(
                    features: features,
                    frameOffset: frameOffset,
                    validFrames: sliceFrames,
                    bucketFrames: bucket,
                    featureDim: senseVoiceFeatureDim
                ),
                let speechLengths = try? makeInt32ScalarMultiArray(Int32(sliceFrames)),
                let language = try? makeInt32ScalarMultiArray(senseVoiceLanguageAutoID),
                let textnorm = try? makeInt32ScalarMultiArray(senseVoiceTextNormWithITNID),
                let encoderInput = try? MLDictionaryFeatureProvider(dictionary: [
                    "speech": MLFeatureValue(multiArray: speech),
                    "speech_lengths": MLFeatureValue(multiArray: speechLengths),
                    "language": MLFeatureValue(multiArray: language),
                    "textnorm": MLFeatureValue(multiArray: textnorm)
                ]),
                let encoderOutput = try? pipeline.encoderInt8.prediction(from: encoderInput),
                let logits = encoderOutput.featureValue(for: "ctc_logits")?.multiArrayValue
                else {
                    return nil
                }

                switch argmaxSenseVoiceLogits(
                    logits: logits,
                    validFrames: sliceFrames + senseVoiceQueryTokenFrames,
                    vocabularyCount: pipeline.vocabulary.count,
                    scratchRow: &scratchRow
                ) {
                case .ok(let tokenIDs):
                    let piece = decodeSenseVoiceCTCTokenIDs(tokenIDs, vocabulary: pipeline.vocabulary)
                    if !piece.isEmpty {
                        chunks.append(piece)
                    }
                case .nanOrInfiniteDetected, .invalidShape:
                    return nil
                }
                frameOffset += sliceFrames
            }
        }
        return joinTranscriptChunks(chunks)
    }

    private static func invokeNcnnPolishPreviewFFI(
        modelsDirectory: URL?,
        rawText: String,
        profileTag: UInt32,
        selectedText: String,
        qwenModeTag: UInt32,
        qwenBackendTag: UInt32 = 2
    ) -> (text: String, tierRaw: UInt32, latencyMs: UInt64)? {
        let rawUTF8 = Array(rawText.utf8)
        let selUTF8 = Array(selectedText.utf8)
        var capacity = max(1024, rawUTF8.count * 4 + 256)
        var buffer = [CChar](repeating: 0, count: capacity)
        var written: Int = 0
        var tierRaw: UInt32 = 0
        var latencyMs: UInt64 = 0

        func runCall(buf: inout [CChar], cap: Int) -> Int32 {
            buf.withUnsafeMutableBufferPointer { outSlice in
                let outPtr = outSlice.baseAddress
                func invokeWithDir(_ dirPtr: UnsafePointer<CChar>?) -> Int32 {
                    rawUTF8.withUnsafeBufferPointer { rawSlice in
                        selUTF8.withUnsafeBufferPointer { selSlice in
                            let rawPtr = rawSlice.baseAddress?.withMemoryRebound(to: CChar.self, capacity: rawSlice.count) { $0 }
                            let selPtr = selSlice.baseAddress?.withMemoryRebound(to: CChar.self, capacity: selSlice.count) { $0 }
                            return vf_ncnn_polish_preview_with_backend(
                                dirPtr,
                                rawPtr,
                                rawSlice.count,
                                profileTag,
                                selPtr,
                                selSlice.count,
                                qwenModeTag,
                                qwenBackendTag,
                                outPtr,
                                cap,
                                &written,
                                &tierRaw,
                                &latencyMs
                            )
                        }
                    }
                }
                if let path = modelsDirectory?.path, !path.isEmpty {
                    return path.withCString { invokeWithDir($0) }
                }
                return invokeWithDir(nil)
            }
        }

        var rc = runCall(buf: &buffer, cap: capacity)
        if rc == Int32(VF_ERR_BUFFER_TOO_SMALL.rawValue) && written > 0 {
            capacity = written + 2
            buffer = [CChar](repeating: 0, count: capacity)
            written = 0
            rc = runCall(buf: &buffer, cap: capacity)
        }
        guard rc == Int32(VF_OK.rawValue) else {
            vf_clear_last_error()
            return nil
        }
        let safeCount = min(written, buffer.count)
        let bytes = buffer.prefix(safeCount).map { UInt8(bitPattern: $0) }
        return (
            text: String(decoding: bytes, as: UTF8.self),
            tierRaw: tierRaw,
            latencyMs: latencyMs
        )
    }

    private final class EphemeralFastPolishContext {
        let rawUTF8: [UInt8]
        let bypassNeural: Bool
        var committedText: String = ""

        init(rawText: String, bypassNeural: Bool) {
            self.rawUTF8 = Array(rawText.utf8)
            self.bypassNeural = bypassNeural
        }
    }

    private static func computeDeterministicFastPolish(
        rawText: String,
        profileTag: UInt32,
        selectedText: String
    ) -> String {
        let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }

        if let preview = invokeNcnnPolishPreviewFFI(
            modelsDirectory: nil,
            rawText: trimmed,
            profileTag: profileTag,
            selectedText: selectedText,
            qwenModeTag: 2
        ),
        !preview.text.isEmpty
        {
            return preview.text
        }

        let box = EphemeralFastPolishContext(
            rawText: trimmed,
            bypassNeural: profileTag != ANEPolishProfile.selectedTextCommand.rawValue
        )
        let retained = Unmanaged.passRetained(box)
        defer { retained.release() }

        var vtable = VfNeuralBackendVTable(
            user_data: retained.toOpaque(),
            vad_frame_samples: 512,
            vad_sample_rate_hz: 16_000,
            vad_prob: { _, _, _, _, outProb in
                outProb?.pointee = 0.9
                return Int32(VF_OK.rawValue)
            },
            stream_push_pcm: { _, _, _, _, outBuf, outCap, outWritten in
                outWritten?.pointee = 0
                if let outBuf, outCap > 0 { outBuf[0] = 0 }
                return Int32(VF_OK.rawValue)
            },
            stream_reset: { _ in Int32(VF_OK.rawValue) },
            final_transcribe: { userData, outBuf, outCap, outWritten in
                guard let userData else { return Int32(VF_ERR_INVALID_VALUE.rawValue) }
                let ctx = Unmanaged<EphemeralFastPolishContext>.fromOpaque(userData).takeUnretainedValue()
                outWritten?.pointee = ctx.rawUTF8.count
                guard let outBuf, outCap > ctx.rawUTF8.count else {
                    return Int32(VF_ERR_BUFFER_TOO_SMALL.rawValue)
                }
                for (i, b) in ctx.rawUTF8.enumerated() {
                    outBuf[i] = CChar(bitPattern: b)
                }
                outBuf[ctx.rawUTF8.count] = 0
                return Int32(VF_OK.rawValue)
            },
            neural_polish: { userData, _, _, _, _, _, _, outBuf, outCap, outWritten in
                guard let userData else { return Int32(VF_ERR_INVALID_VALUE.rawValue) }
                let ctx = Unmanaged<EphemeralFastPolishContext>.fromOpaque(userData).takeUnretainedValue()
                guard ctx.bypassNeural else {
                    outWritten?.pointee = 0
                    if let outBuf, outCap > 0 { outBuf[0] = 0 }
                    return Int32(VF_OK.rawValue)
                }
                outWritten?.pointee = ctx.rawUTF8.count
                guard let outBuf, outCap > ctx.rawUTF8.count else {
                    return Int32(VF_ERR_BUFFER_TOO_SMALL.rawValue)
                }
                for (i, b) in ctx.rawUTF8.enumerated() {
                    outBuf[i] = CChar(bitPattern: b)
                }
                outBuf[ctx.rawUTF8.count] = 0
                return Int32(VF_OK.rawValue)
            },
            destroy: nil
        )

        var callbacks = VfClientCallbacks(
            user_data: retained.toOpaque(),
            on_set_preedit: nil,
            on_clear_preedit: nil,
            on_commit_text: { userData, utf8Ptr, utf8Len, _ in
                guard let userData else { return Int32(VF_ERR_INVALID_VALUE.rawValue) }
                let ctx = Unmanaged<EphemeralFastPolishContext>.fromOpaque(userData).takeUnretainedValue()
                if let utf8Ptr, utf8Len > 0 {
                    let rawPtr = UnsafeRawPointer(utf8Ptr).assumingMemoryBound(to: UInt8.self)
                    let buf = UnsafeBufferPointer(start: rawPtr, count: utf8Len)
                    let cleanLen = (buf.last == 0) ? (utf8Len - 1) : utf8Len
                    if cleanLen > 0 {
                        ctx.committedText = String(decoding: buf.prefix(cleanLen), as: UTF8.self)
                    }
                }
                return Int32(VF_OK.rawValue)
            },
            on_replace_last_commit: nil,
            on_hud_update: nil,
            on_clipboard_fallback: nil,
            destroy: nil
        )

        var handle: OpaquePointer?
        let createRC = withUnsafePointer(to: &vtable) { vtPtr in
            withUnsafePointer(to: &callbacks) { cbPtr in
                vf_session_create(vtPtr, cbPtr, &handle)
            }
        }
        guard createRC == Int32(VF_OK.rawValue), let session = handle else {
            vf_clear_last_error()
            return trimmed
        }
        defer { vf_session_destroy(session) }

        let localeStr = Locale.current.identifier
        let hasSelection = !selectedText.isEmpty
        localeStr.withCString { localePtr in
            selectedText.withCString { selPtr in
                "".withCString { emptyPtr in
                    var cCtx = VfContextSnapshot(
                        profile_tag: profileTag,
                        chinese_script_tag: 0,
                        app_name: emptyPtr,
                        app_id: emptyPtr,
                        window_title: emptyPtr,
                        locale: localePtr,
                        language_hint: nil,
                        cursor_before: emptyPtr,
                        cursor_after: emptyPtr,
                        selected_text: hasSelection ? selPtr : nil,
                        screen_context: nil,
                        is_secure_field: false,
                        supports_inline_preedit: true
                    )
                    _ = withUnsafePointer(to: &cCtx) { ptr in
                        vf_session_trigger_down(session, 1_000, ptr)
                    }
                }
            }
        }
        let dummyAudio = [Float](repeating: 0.12, count: 1_600)
        dummyAudio.withUnsafeBufferPointer { buf in
            _ = vf_session_push_audio(session, buf.baseAddress, buf.count, 16_000, 1_100)
        }
        _ = vf_session_trigger_up(session, 1_450)
        vf_clear_last_error()

        return box.committedText.isEmpty ? trimmed : box.committedText
    }
}
