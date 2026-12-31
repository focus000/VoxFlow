@preconcurrency import AVFoundation
import AppKit
import CoreMLANEBridge
import CryptoKit
import Darwin
import Foundation
import Observation
import RustCoreBridge
import os

/// Errors thrown while encoding or decoding `16 kHz` mono RIFF WAVE diagnostic captures.
public enum DebugWavIOError: Error, Sendable, Equatable {
    case invalidRIFFHeader
    case unsupportedAudioFormat(UInt16)
    case invalidChannelCount(UInt16)
    case missingFmtOrDataChunk
}

/// Origin hardware path of a captured diagnostic utterance.
public enum DebugAudioCaptureSource: String, Sendable, Codable, Equatable {
    case localMicrophone = "Local Microphone"
    case ankerBeanBLE = "Anker Bean D3200 BLE"
}

/// Saved `.wav` artifact variant targeted during 1-click A/B model re-evaluation.
public enum DebugWavVariant: String, Sendable, Codable, Equatable {
    case ankerBeanRaw = "Anker Bean Raw WAV"
    case conditionedPipeline = "Conditioned Pipeline WAV"
}

/// Availability and SHA-256 download progress of the `ncnn` comparison model bundle on macOS.
public enum NcnnModelInstallState: Sendable, Equatable {
    case ready(URL)
    case notInstalled
    case downloading(String)
    case failed(String)

    /// True when a verified `ncnn` model directory is available on disk.
    public var isReady: Bool {
        if case .ready = self {
            return true
        }
        return false
    }

    /// True while an archive download or extraction is actively running.
    public var isDownloading: Bool {
        if case .downloading = self {
            return true
        }
        return false
    }

    /// Human-readable status text for the Debug Inspector model bar.
    public var statusLabel: String {
        switch self {
        case .ready(let url):
            return "ncnn Ready (\(url.lastPathComponent))"
        case .notInstalled:
            return "ncnn Not Installed"
        case .downloading(let progress):
            return progress
        case .failed(let message):
            return "ncnn Download Failed · \(message)"
        }
    }
}

/// Availability and SHA-256 download progress of the base Apple Silicon CoreML ANE SenseVoice & Silero VAD bundle.
public enum CoreMLModelInstallState: Sendable, Equatable {
    case ready(URL)
    case notInstalled
    case downloading(String)
    case failed(String)

    public var isReady: Bool {
        if case .ready = self {
            return true
        }
        return false
    }

    public var isDownloading: Bool {
        if case .downloading = self {
            return true
        }
        return false
    }

    public var statusLabel: String {
        switch self {
        case .ready:
            return "CoreML ANE Ready"
        case .notInstalled:
            return "CoreML Bundle Missing"
        case .downloading(let progress):
            return progress
        case .failed(let message):
            return "CoreML Download Failed · \(message)"
        }
    }
}

/// Optional on-demand ASR and SLM bundles downloadable atomically from the Debug Inspector.
public enum DebugDownloadableModelBundle: String, CaseIterable, Sendable, Identifiable, Codable, Equatable {
    case baseNcnnComparisonPack = "ncnn-base-pack"
    case qwen3Asr0_6BInt8 = "qwen3-asr-0.6b-int8"
    case qwen3Asr1_7BInt8 = "qwen3-asr-1.7b-int8"
    case coremlQwen3_4BAne = "qwen3-4b-ane"
    case ncnnQwen35_2BInt8 = "qwen3.5-2b-int8"
    case ncnnQwen35_4BInt8 = "qwen3.5-4b-int8"

    public var id: String { rawValue }

    /// Compact engineering title shown on Debug Inspector bundle pills.
    public var shortTitle: String {
        switch self {
        case .baseNcnnComparisonPack:
            return "ncnn Base Pack"
        case .qwen3Asr0_6BInt8:
            return "Qwen3-ASR-0.6B"
        case .qwen3Asr1_7BInt8:
            return "Qwen3-ASR-1.7B"
        case .coremlQwen3_4BAne:
            return "CoreML Qwen3-4B ANE"
        case .ncnnQwen35_2BInt8:
            return "ncnn Qwen3.5-2B"
        case .ncnnQwen35_4BInt8:
            return "ncnn Qwen3.5-4B"
        }
    }

    /// Download payload size label rendered with monospaced digits.
    public var sizeLabel: String {
        switch self {
        case .baseNcnnComparisonPack:
            return "0.9 GB"
        case .qwen3Asr0_6BInt8:
            return "1.1 GB"
        case .qwen3Asr1_7BInt8:
            return "2.6 GB"
        case .coremlQwen3_4BAne:
            return "2.9 GB"
        case .ncnnQwen35_2BInt8:
            return "2.3 GB"
        case .ncnnQwen35_4BInt8:
            return "4.8 GB"
        }
    }

    /// Subdirectory name under `models/` (or `models/coreml-ane/` for `.coremlQwen3_4BAne`).
    public var subdirectoryName: String {
        rawValue
    }

    /// True when the bundle requires `silero-vad/silero.ncnn.{param,bin}` in the `models/` root.
    public var requiresSileroVad: Bool {
        self == .qwen3Asr0_6BInt8 || self == .qwen3Asr1_7BInt8
    }

    /// Default upstream mirror base URLs for multi-file atomic downloads.
    public var defaultMirrorBaseURLs: [URL] {
        switch self {
        case .baseNcnnComparisonPack:
            return [DebugCaptureStore.ncnnArchiveReleaseURL]
        case .qwen3Asr0_6BInt8:
            return [URL(string: "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_asr_0.6b_int8")!]
        case .qwen3Asr1_7BInt8:
            return [URL(string: "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3_asr_1.7b_int8")!]
        case .coremlQwen3_4BAne:
            return [
                URL(string: "https://huggingface.co/anemll/anemll-Qwen3-4B-ctx1024_0.3.0/resolve/main")!,
                URL(string: "https://hf-mirror.com/anemll/anemll-Qwen3-4B-ctx1024_0.3.0/resolve/main")!
            ]
        case .ncnnQwen35_2BInt8:
            return [URL(string: "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3.5_2b_int8")!]
        case .ncnnQwen35_4BInt8:
            return [URL(string: "https://mirrors.sdu.edu.cn/ncnn_modelzoo/qwen3.5_4b_int8")!]
        }
    }
}

/// Availability and atomic download progress for an optional `DebugDownloadableModelBundle`.
public enum OptionalModelBundleInstallState: Sendable, Equatable {
    case ready(URL)
    case notInstalled
    case downloading(String)
    case failed(String)

    public var isReady: Bool {
        if case .ready = self {
            return true
        }
        return false
    }

    public var isDownloading: Bool {
        if case .downloading = self {
            return true
        }
        return false
    }

    public func statusBadgeText(for bundle: DebugDownloadableModelBundle) -> String {
        switch self {
        case .ready:
            return "\(bundle.shortTitle) · Ready"
        case .notInstalled:
            return "\(bundle.shortTitle) · \(bundle.sizeLabel)"
        case .downloading(let progress):
            return progress
        case .failed(let message):
            return "\(bundle.shortTitle) Failed · \(message)"
        }
    }
}

/// Result of re-running a captured `.wav` utterance under an explicit ASR model and Qwen SLM configuration.
public struct DebugABComparisonRun: Identifiable, Sendable, Codable, Equatable {
    public let id: UUID
    public let evaluatedAt: Date
    public let wavVariant: DebugWavVariant
    public let asrModel: DebugASRModelChoice
    public let qwenMode: DebugQwenPolishMode
    public let qwenBackend: DebugQwenBackendChoice
    public let rawTranscript: String
    public let deterministicText: String
    public let finalText: String
    public let asrBackendUsed: String
    public let polishEngineUsed: String
    public let asrLatencyMs: Double
    public let polishLatencyMs: Double

    /// Combined end-to-end ASR + polish evaluation latency in milliseconds.
    public var totalLatencyMs: Double {
        asrLatencyMs + polishLatencyMs
    }

    public init(
        id: UUID = UUID(),
        evaluatedAt: Date = Date(),
        wavVariant: DebugWavVariant,
        asrModel: DebugASRModelChoice,
        qwenMode: DebugQwenPolishMode,
        qwenBackend: DebugQwenBackendChoice,
        rawTranscript: String,
        deterministicText: String,
        finalText: String,
        asrBackendUsed: String,
        polishEngineUsed: String,
        asrLatencyMs: Double,
        polishLatencyMs: Double
    ) {
        self.id = id
        self.evaluatedAt = evaluatedAt
        self.wavVariant = wavVariant
        self.asrModel = asrModel
        self.qwenMode = qwenMode
        self.qwenBackend = qwenBackend
        self.rawTranscript = rawTranscript
        self.deterministicText = deterministicText
        self.finalText = finalText
        self.asrBackendUsed = asrBackendUsed
        self.polishEngineUsed = polishEngineUsed
        self.asrLatencyMs = asrLatencyMs
        self.polishLatencyMs = polishLatencyMs
    }
}

/// Capture record pairing saved `16 kHz` WAV artifacts with stage transcripts, latencies, ground-truth metrics, multi-model matrix evaluations, and feedback receipts.
public struct DebugUtteranceRecord: Identifiable, Sendable, Codable, Equatable {
    public let id: UUID
    public let sessionID: UInt64
    public let capturedAt: Date
    public let source: DebugAudioCaptureSource
    public let appName: String
    public let appBundleID: String
    public let windowTitle: String
    public let localeIdentifier: String
    public let languageHint: String?
    public let cursorBefore: String
    public let cursorAfter: String
    public let screenContext: String?
    public let isSecureField: Bool
    public let contextProfile: VoxContextProfileTag
    public let selectedText: String
    public let durationSeconds: Double
    public let pipelineSampleCount: Int
    public let beanRawSampleCount: Int
    public var pipelineWavURL: URL
    public var beanRawWavURL: URL?
    public let rawTranscript: String
    public let polishedTranscript: String
    public let qwenOutputText: String?
    public let asrModelChoice: DebugASRModelChoice
    public let qwenPolishMode: DebugQwenPolishMode
    public let qwenBackendChoice: DebugQwenBackendChoice
    public let asrBackendUsed: String
    public let polishEngineUsed: String
    public let asrLatencyMs: Double
    public let polishLatencyMs: Double
    public let totalLatencyMs: Double
    public var comparisonRuns: [DebugABComparisonRun]
    public var expectedTranscript: String
    public var errorTags: [String]
    public var feedbackNotes: String
    public var includeAppContext: Bool
    public var savedCaseDir: String?
    public var savedFlacPath: String?
    public var hfDatasetUrl: String?
    public var hfRepoId: String?
    public var evalMatrixReport: VoxUtteranceEvalReport?
    public var evalParetoChart: VoxParetoBenchmarkChart?
    public var liveMetrics: VoxUtteranceEvalMetrics?

    private enum CodingKeys: String, CodingKey {
        case id
        case sessionID
        case capturedAt
        case source
        case appName
        case appBundleID
        case windowTitle
        case localeIdentifier
        case languageHint
        case cursorBefore
        case cursorAfter
        case screenContext
        case isSecureField
        case contextProfile
        case selectedText
        case durationSeconds
        case pipelineSampleCount
        case beanRawSampleCount
        case pipelineWavURL
        case beanRawWavURL
        case rawTranscript
        case polishedTranscript
        case qwenOutputText
        case asrModelChoice
        case qwenPolishMode
        case qwenBackendChoice
        case asrBackendUsed
        case polishEngineUsed
        case asrLatencyMs
        case polishLatencyMs
        case totalLatencyMs
        case comparisonRuns
        case expectedTranscript
        case errorTags
        case feedbackNotes
        case includeAppContext
        case savedCaseDir
        case savedFlacPath
        case hfDatasetUrl
        case hfRepoId
        case evalMatrixReport
        case evalParetoChart
        case liveMetrics
    }

    public init(
        id: UUID,
        sessionID: UInt64,
        capturedAt: Date,
        source: DebugAudioCaptureSource,
        appName: String,
        appBundleID: String,
        windowTitle: String = "",
        localeIdentifier: String = Locale.current.identifier,
        languageHint: String? = nil,
        cursorBefore: String = "",
        cursorAfter: String = "",
        screenContext: String? = nil,
        isSecureField: Bool = false,
        contextProfile: VoxContextProfileTag,
        selectedText: String,
        durationSeconds: Double,
        pipelineSampleCount: Int,
        beanRawSampleCount: Int,
        pipelineWavURL: URL,
        beanRawWavURL: URL?,
        rawTranscript: String,
        polishedTranscript: String,
        qwenOutputText: String?,
        asrModelChoice: DebugASRModelChoice,
        qwenPolishMode: DebugQwenPolishMode,
        qwenBackendChoice: DebugQwenBackendChoice,
        asrBackendUsed: String,
        polishEngineUsed: String,
        asrLatencyMs: Double,
        polishLatencyMs: Double,
        totalLatencyMs: Double,
        comparisonRuns: [DebugABComparisonRun],
        expectedTranscript: String = "",
        errorTags: [String] = [],
        feedbackNotes: String = "",
        includeAppContext: Bool = false,
        savedCaseDir: String? = nil,
        savedFlacPath: String? = nil,
        hfDatasetUrl: String? = nil,
        hfRepoId: String? = nil,
        evalMatrixReport: VoxUtteranceEvalReport? = nil,
        evalParetoChart: VoxParetoBenchmarkChart? = nil,
        liveMetrics: VoxUtteranceEvalMetrics? = nil
    ) {
        self.id = id
        self.sessionID = sessionID
        self.capturedAt = capturedAt
        self.source = source
        self.appName = appName
        self.appBundleID = appBundleID
        self.windowTitle = windowTitle
        self.localeIdentifier = localeIdentifier
        self.languageHint = languageHint
        self.cursorBefore = cursorBefore
        self.cursorAfter = cursorAfter
        self.screenContext = screenContext
        self.isSecureField = isSecureField
        self.contextProfile = contextProfile
        self.selectedText = selectedText
        self.durationSeconds = durationSeconds
        self.pipelineSampleCount = pipelineSampleCount
        self.beanRawSampleCount = beanRawSampleCount
        self.pipelineWavURL = pipelineWavURL
        self.beanRawWavURL = beanRawWavURL
        self.rawTranscript = rawTranscript
        self.polishedTranscript = polishedTranscript
        self.qwenOutputText = qwenOutputText
        self.asrModelChoice = asrModelChoice
        self.qwenPolishMode = qwenPolishMode
        self.qwenBackendChoice = qwenBackendChoice
        self.asrBackendUsed = asrBackendUsed
        self.polishEngineUsed = polishEngineUsed
        self.asrLatencyMs = asrLatencyMs
        self.polishLatencyMs = polishLatencyMs
        self.totalLatencyMs = totalLatencyMs
        self.comparisonRuns = comparisonRuns
        self.expectedTranscript = expectedTranscript
        self.errorTags = errorTags
        self.feedbackNotes = feedbackNotes
        self.includeAppContext = includeAppContext
        self.savedCaseDir = savedCaseDir
        self.savedFlacPath = savedFlacPath
        self.hfDatasetUrl = hfDatasetUrl
        self.hfRepoId = hfRepoId
        self.evalMatrixReport = evalMatrixReport
        self.evalParetoChart = evalParetoChart
        self.liveMetrics = liveMetrics
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try c.decode(UUID.self, forKey: .id)
        self.sessionID = try c.decode(UInt64.self, forKey: .sessionID)
        self.capturedAt = try c.decode(Date.self, forKey: .capturedAt)
        self.source = try c.decode(DebugAudioCaptureSource.self, forKey: .source)
        self.appName = try c.decode(String.self, forKey: .appName)
        self.appBundleID = try c.decode(String.self, forKey: .appBundleID)
        self.windowTitle = try c.decodeIfPresent(String.self, forKey: .windowTitle) ?? ""
        self.localeIdentifier = try c.decodeIfPresent(String.self, forKey: .localeIdentifier) ?? Locale.current.identifier
        self.languageHint = try c.decodeIfPresent(String.self, forKey: .languageHint)
        self.cursorBefore = try c.decodeIfPresent(String.self, forKey: .cursorBefore) ?? ""
        self.cursorAfter = try c.decodeIfPresent(String.self, forKey: .cursorAfter) ?? ""
        self.screenContext = try c.decodeIfPresent(String.self, forKey: .screenContext)
        self.isSecureField = try c.decodeIfPresent(Bool.self, forKey: .isSecureField) ?? false
        self.contextProfile = try c.decode(VoxContextProfileTag.self, forKey: .contextProfile)
        self.selectedText = try c.decode(String.self, forKey: .selectedText)
        self.durationSeconds = try c.decode(Double.self, forKey: .durationSeconds)
        self.pipelineSampleCount = try c.decode(Int.self, forKey: .pipelineSampleCount)
        self.beanRawSampleCount = try c.decode(Int.self, forKey: .beanRawSampleCount)
        self.pipelineWavURL = try c.decode(URL.self, forKey: .pipelineWavURL)
        self.beanRawWavURL = try c.decodeIfPresent(URL.self, forKey: .beanRawWavURL)
        self.rawTranscript = try c.decode(String.self, forKey: .rawTranscript)
        self.polishedTranscript = try c.decode(String.self, forKey: .polishedTranscript)
        self.qwenOutputText = try c.decodeIfPresent(String.self, forKey: .qwenOutputText)
        self.asrModelChoice = try c.decode(DebugASRModelChoice.self, forKey: .asrModelChoice)
        self.qwenPolishMode = try c.decode(DebugQwenPolishMode.self, forKey: .qwenPolishMode)
        self.qwenBackendChoice = try c.decode(DebugQwenBackendChoice.self, forKey: .qwenBackendChoice)
        self.asrBackendUsed = try c.decode(String.self, forKey: .asrBackendUsed)
        self.polishEngineUsed = try c.decode(String.self, forKey: .polishEngineUsed)
        self.asrLatencyMs = try c.decode(Double.self, forKey: .asrLatencyMs)
        self.polishLatencyMs = try c.decode(Double.self, forKey: .polishLatencyMs)
        self.totalLatencyMs = try c.decode(Double.self, forKey: .totalLatencyMs)
        self.comparisonRuns = try c.decodeIfPresent([DebugABComparisonRun].self, forKey: .comparisonRuns) ?? []
        self.expectedTranscript = try c.decodeIfPresent(String.self, forKey: .expectedTranscript) ?? ""
        self.errorTags = try c.decodeIfPresent([String].self, forKey: .errorTags) ?? []
        self.feedbackNotes = try c.decodeIfPresent(String.self, forKey: .feedbackNotes) ?? ""
        self.includeAppContext = try c.decodeIfPresent(Bool.self, forKey: .includeAppContext) ?? false
        self.savedCaseDir = try c.decodeIfPresent(String.self, forKey: .savedCaseDir)
        self.savedFlacPath = try c.decodeIfPresent(String.self, forKey: .savedFlacPath)
        self.hfDatasetUrl = try c.decodeIfPresent(String.self, forKey: .hfDatasetUrl)
        self.hfRepoId = try c.decodeIfPresent(String.self, forKey: .hfRepoId)
        self.evalMatrixReport = try c.decodeIfPresent(VoxUtteranceEvalReport.self, forKey: .evalMatrixReport)
        self.evalParetoChart = try c.decodeIfPresent(VoxParetoBenchmarkChart.self, forKey: .evalParetoChart)
        self.liveMetrics = try c.decodeIfPresent(VoxUtteranceEvalMetrics.self, forKey: .liveMetrics)
    }

    /// True when an unconditioned Anker Bean Opus-decoded raw WAV was captured alongside the conditioned pipeline WAV.
    public var hasBeanRawWav: Bool {
        beanRawWavURL != nil
    }
}

private struct DebugCaptureIndexEnvelope: Codable {
    var schemaVersion: Int = 1
    var selectedRecordID: UUID?
    var records: [DebugUtteranceRecord]
}

private final class AudioPlayerFinishRelay: NSObject, AVAudioPlayerDelegate, Sendable {
    let onFinished: @Sendable () -> Void

    init(onFinished: @escaping @Sendable () -> Void) {
        self.onFinished = onFinished
    }

    func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        onFinished()
    }

    func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        onFinished()
    }
}

/// Bounded 20-utterance diagnostic store managing `16 kHz` PCM16 WAV artifacts, atomic `0600` `debug_index.json` persistence, `Password Shield` zero-logging enforcement, inline audio playback, and SHA-256-verified model installation.
@Observable
@MainActor
public final class DebugCaptureStore {
    public nonisolated static let maxRetainedRecords = 20
    public nonisolated static let nominalSampleRateHz: UInt32 = 16_000
    public nonisolated static let indexFilename = "debug_index.json"
    public nonisolated static let ncnnArchiveFallbackTag = "v0.1.13"
    public nonisolated static let ncnnArchiveReleaseURL = URL(
        string: "https://github.com/focus000/VoxFlow/releases/download/v0.1.13/voxflow-models-ncnn-v0.1.13.tar.gz"
    )!
    public nonisolated static let ncnnArchiveExpectedSHA256 = "d5316098472f07e8d9f49cee7dfc4e15e2e06d4182ebf02bddd8f54c7a48b46e"
    public nonisolated static let sileroVadArchiveURL = URL(
        string: "https://github.com/k2-fsa/sherpa-ncnn/releases/download/models/sherpa-ncnn-silero-vad.tar.bz2"
    )!

    public let storageDirectory: URL
    public private(set) var records: [DebugUtteranceRecord] = []
    public var selectedRecordID: UUID?
    public private(set) var playingURL: URL?
    public private(set) var isPasswordShieldActive: Bool = false
    public private(set) var isReevaluatingRecord: Bool = false
    public private(set) var isCoreMLBundleInstalled: Bool = false
    public private(set) var coremlModelState: CoreMLModelInstallState = .notInstalled
    public private(set) var ncnnModelState: NcnnModelInstallState = .notInstalled
    public private(set) var optionalBundleStates: [DebugDownloadableModelBundle: OptionalModelBundleInstallState] = Dictionary(
        uniqueKeysWithValues: DebugDownloadableModelBundle.allCases.map { ($0, .notInstalled) }
    )

    @ObservationIgnored
    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "DebugCaptureStore")
    @ObservationIgnored
    private var audioPlayer: AVAudioPlayer?
    @ObservationIgnored
    private var playerRelay: AudioPlayerFinishRelay?
    @ObservationIgnored
    private var lastIssuedTimestampMs: UInt64 = 0

    /// Persisted `debug_index.json` file URL inside `storageDirectory`.
    public nonisolated var indexFileURL: URL {
        storageDirectory.appendingPathComponent(Self.indexFilename, isDirectory: false)
    }

    /// Currently selected `DebugUtteranceRecord` in the Captured Recordings & A/B Lab list.
    public var selectedRecord: DebugUtteranceRecord? {
        if let selectedRecordID,
           let matched = records.first(where: { $0.id == selectedRecordID })
        {
            return matched
        }
        return records.first
    }

    /// Resolves the default `~/Library/Application Support/VoxFlow/DebugCaptures` directory.
    public nonisolated static func defaultStorageDirectory() -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        return base
            .appendingPathComponent("VoxFlow", isDirectory: true)
            .appendingPathComponent("DebugCaptures", isDirectory: true)
    }

    /// Resolves the default user-level `~/Library/Application Support/VoxFlow/models` directory for `ncnn` weights.
    public nonisolated static func defaultUserNcnnModelsDirectory() -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        return base
            .appendingPathComponent("VoxFlow", isDirectory: true)
            .appendingPathComponent("models", isDirectory: true)
    }

    /// Resolves the default user-level `~/Library/Application Support/VoxFlow/models/coreml-ane` directory for optional CoreML ANE SLM bundles.
    public nonisolated static func defaultUserCoreMLModelsDirectory() -> URL {
        CoreMLANERunner.defaultUserDownloadedCoreMLDirectory()
    }

    /// Maps an ASR recognizer selection to its optional downloadable bundle, if applicable.
    public nonisolated static func optionalBundle(
        for asrChoice: DebugASRModelChoice
    ) -> DebugDownloadableModelBundle? {
        switch asrChoice {
        case .ncnnSenseVoiceInt8, .ncnnZipformerBilingual:
            return .baseNcnnComparisonPack
        case .ncnnQwen3Asr0_6B:
            return .qwen3Asr0_6BInt8
        case .ncnnQwen3Asr1_7B:
            return .qwen3Asr1_7BInt8
        case .auto, .coremlSenseVoiceANE, .appleOnDeviceSpeech:
            return nil
        }
    }

    /// Maps a Qwen backend selection to its optional downloadable bundle, if applicable.
    public nonisolated static func optionalBundle(
        for qwenBackend: DebugQwenBackendChoice
    ) -> DebugDownloadableModelBundle? {
        switch qwenBackend {
        case .ncnnQwenInt8:
            return .baseNcnnComparisonPack
        case .coremlQwen3_4B:
            return .coremlQwen3_4BAne
        case .ncnnQwen35_2B:
            return .ncnnQwen35_2BInt8
        case .ncnnQwen35_4B:
            return .ncnnQwen35_4BInt8
        case .auto, .coremlQwenANE:
            return nil
        }
    }

    /// Current install or download state for `bundle`.
    public func bundleState(for bundle: DebugDownloadableModelBundle) -> OptionalModelBundleInstallState {
        optionalBundleStates[bundle] ?? .notInstalled
    }

    public init(storageDirectory: URL? = nil) {
        self.storageDirectory = storageDirectory ?? Self.defaultStorageDirectory()
        self.playerRelay = AudioPlayerFinishRelay { [weak self] in
            Task { @MainActor [weak self] in
                self?.playingURL = nil
                self?.audioPlayer = nil
            }
        }
        loadPersistedIndexIfAvailable()
    }

    /// Enforces the `Password Shield` invariant across Bean raw capture, `CoreMLANERunner` buffers, and active debug state.
    public func applySecureFieldShield(
        isSecureField: Bool,
        beanSession: VoxBeanSession?,
        aneRunner: CoreMLANERunner?
    ) {
        if isSecureField {
            isPasswordShieldActive = true
            beanSession?.setRawCaptureEnabled(false)
            beanSession?.clearRawUtterance()
            aneRunner?.setDebugSecureFieldSuppression(true)
            aneRunner?.clearSealedDebugUtterance()
        } else if isPasswordShieldActive {
            isPasswordShieldActive = false
            beanSession?.setRawCaptureEnabled(true)
            aneRunner?.setDebugSecureFieldSuppression(false)
        }
    }

    /// Atomically persists a completed non-secure utterance (`utt-<timestamp>-<sessionId>-pipeline.wav` and optional `utt-<timestamp>-<sessionId>-bean-raw.wav`), evicting entries past 20.
    @discardableResult
    public func recordUtterance(
        sessionID: UInt64,
        capturedAt: Date = Date(),
        source: DebugAudioCaptureSource,
        context: EditorContextSnapshot,
        pipelineSamples16k: [Float],
        beanRawSamples16k: [Float],
        rawTranscript: String,
        polishedTranscript: String,
        qwenOutputText: String?,
        asrModelChoice: DebugASRModelChoice,
        qwenPolishMode: DebugQwenPolishMode,
        qwenBackendChoice: DebugQwenBackendChoice,
        asrBackendUsed: String,
        polishEngineUsed: String,
        asrLatencyMs: Double,
        polishLatencyMs: Double,
        beanSession: VoxBeanSession?,
        aneRunner: CoreMLANERunner?
    ) -> DebugUtteranceRecord? {
        if isPasswordShieldActive || context.isSecureField {
            beanSession?.setRawCaptureEnabled(false)
            beanSession?.clearRawUtterance()
            aneRunner?.setDebugSecureFieldSuppression(true)
            aneRunner?.clearSealedDebugUtterance()
            return nil
        }

        let effectivePipelineSamples = pipelineSamples16k.isEmpty ? beanRawSamples16k : pipelineSamples16k
        guard !effectivePipelineSamples.isEmpty || !rawTranscript.isEmpty || !polishedTranscript.isEmpty else {
            return nil
        }

        let fm = FileManager.default
        do {
            try fm.createDirectory(at: storageDirectory, withIntermediateDirectories: true)
        } catch {
            return nil
        }

        let rawTimestampMs = UInt64(max(0.0, capturedAt.timeIntervalSince1970 * 1_000.0))
        let uniqueTimestampMs = max(rawTimestampMs, lastIssuedTimestampMs + 1)
        lastIssuedTimestampMs = uniqueTimestampMs

        let pipelineFilename = "utt-\(uniqueTimestampMs)-\(sessionID)-pipeline.wav"
        let pipelineURL = storageDirectory.appendingPathComponent(pipelineFilename, isDirectory: false)
        do {
            try Self.writePCM16Mono16kWAV(samples: effectivePipelineSamples, to: pipelineURL)
        } catch {
            return nil
        }

        var writtenBeanRawURL: URL?
        if !beanRawSamples16k.isEmpty {
            let beanFilename = "utt-\(uniqueTimestampMs)-\(sessionID)-bean-raw.wav"
            let candidateURL = storageDirectory.appendingPathComponent(beanFilename, isDirectory: false)
            if (try? Self.writePCM16Mono16kWAV(samples: beanRawSamples16k, to: candidateURL)) != nil {
                writtenBeanRawURL = candidateURL
            }
        }

        let resolvedSource: DebugAudioCaptureSource = (writtenBeanRawURL != nil || source == .ankerBeanBLE)
            ? .ankerBeanBLE
            : .localMicrophone
        let sampleCount = max(effectivePipelineSamples.count, beanRawSamples16k.count)
        let durationSec = Double(sampleCount) / Double(Self.nominalSampleRateHz)

        let record = DebugUtteranceRecord(
            id: UUID(),
            sessionID: sessionID,
            capturedAt: capturedAt,
            source: resolvedSource,
            appName: context.appName.isEmpty ? "Focused App" : context.appName,
            appBundleID: context.appBundleID,
            windowTitle: context.windowTitle,
            localeIdentifier: context.localeIdentifier,
            languageHint: context.languageHint,
            cursorBefore: context.cursorBefore,
            cursorAfter: context.cursorAfter,
            screenContext: context.screenContext,
            isSecureField: false,
            contextProfile: context.profile,
            selectedText: context.selectedText ?? "",
            durationSeconds: durationSec,
            pipelineSampleCount: effectivePipelineSamples.count,
            beanRawSampleCount: beanRawSamples16k.count,
            pipelineWavURL: pipelineURL,
            beanRawWavURL: writtenBeanRawURL,
            rawTranscript: rawTranscript,
            polishedTranscript: polishedTranscript,
            qwenOutputText: qwenOutputText,
            asrModelChoice: asrModelChoice,
            qwenPolishMode: qwenPolishMode,
            qwenBackendChoice: qwenBackendChoice,
            asrBackendUsed: asrBackendUsed,
            polishEngineUsed: polishEngineUsed,
            asrLatencyMs: asrLatencyMs,
            polishLatencyMs: polishLatencyMs,
            totalLatencyMs: asrLatencyMs + polishLatencyMs,
            comparisonRuns: []
        )

        records.insert(record, at: 0)
        if selectedRecordID == nil {
            selectedRecordID = record.id
        }
        evictOverflowRecordsIfNeeded()
        persistIndexAtomically()
        return record
    }

    /// Marks whether an asynchronous A/B re-evaluation pass is in flight.
    public func setReevaluatingRecord(_ active: Bool) {
        isReevaluatingRecord = active
    }

    /// Appends an A/B model comparison run onto `recordID` (newest first) and persists `debug_index.json`.
    public func appendComparisonRun(_ run: DebugABComparisonRun, toRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }) else { return }
        records[idx].comparisonRuns.insert(run, at: 0)
        persistIndexAtomically()
    }

    /// Updates editable ground-truth `expectedTranscript`, live accuracy metrics, and any re-scored matrix/Pareto chart for `recordID`.
    public func updateGroundTruth(
        forRecordID recordID: UUID,
        expectedTranscript: String,
        liveMetrics: VoxUtteranceEvalMetrics?,
        updatedMatrixReport: VoxUtteranceEvalReport? = nil,
        updatedChart: VoxParetoBenchmarkChart? = nil
    ) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].expectedTranscript = expectedTranscript
        records[idx].liveMetrics = liveMetrics
        if let updatedMatrixReport {
            records[idx].evalMatrixReport = updatedMatrixReport
        }
        if let updatedChart {
            records[idx].evalParetoChart = updatedChart
        }
        persistIndexAtomically()
    }

    /// Toggles a stage-mapped feedback error tag (`VoxFeedbackErrorTag.rawValue`) on `recordID`.
    public func toggleErrorTag(_ tagRawValue: String, forRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        if let existing = records[idx].errorTags.firstIndex(of: tagRawValue) {
            records[idx].errorTags.remove(at: existing)
        } else {
            records[idx].errorTags.append(tagRawValue)
        }
        persistIndexAtomically()
    }

    /// Replaces the feedback error tag list on `recordID`.
    public func setErrorTags(_ tags: [String], forRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].errorTags = tags
        persistIndexAtomically()
    }

    /// Updates whether surrounding app & cursor context may be included when packaging a feedback case for `recordID`.
    public func setIncludeAppContext(_ include: Bool, forRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].includeAppContext = include
        persistIndexAtomically()
    }

    /// Updates user feedback notes on `recordID`.
    public func setFeedbackNotes(_ notes: String, forRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].feedbackNotes = notes
        persistIndexAtomically()
    }

    /// Stores a multi-model evaluation matrix report and computed Pareto chart on `recordID`.
    public func setEvalMatrixResult(
        report: VoxUtteranceEvalReport,
        chart: VoxParetoBenchmarkChart,
        forRecordID recordID: UUID
    ) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].evalMatrixReport = report
        records[idx].evalParetoChart = chart
        persistIndexAtomically()
    }

    /// Stores the local evaluation set receipt (`caseDir` and lossless `.flac` path) on `recordID`.
    public func setSavedCaseReceipt(_ receipt: VoxSavedEvalCaseReceipt, forRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].savedCaseDir = receipt.caseDir
        records[idx].savedFlacPath = receipt.dspAudioPath
        persistIndexAtomically()
    }

    /// Stores the private HuggingFace Dataset upload receipt on `recordID`.
    public func setHfUploadReceipt(_ receipt: VoxHfUploadReceipt, forRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }),
              !records[idx].isSecureField
        else {
            return
        }
        records[idx].hfDatasetUrl = receipt.datasetURL
        records[idx].hfRepoId = receipt.repoID
        persistIndexAtomically()
    }

    /// Starts `AVAudioPlayer` playback for a captured `.wav` file, stopping any prior playback.
    @discardableResult
    public func play(url: URL) -> Bool {
        stop()
        guard FileManager.default.fileExists(atPath: url.path) else {
            return false
        }
        do {
            let player = try AVAudioPlayer(contentsOf: url)
            player.delegate = playerRelay
            player.prepareToPlay()
            guard player.play() else {
                return false
            }
            self.audioPlayer = player
            self.playingURL = url
            return true
        } catch {
            return false
        }
    }

    /// Toggles playback for `url`, stopping if `url` is already playing.
    public func togglePlayback(url: URL) {
        if playingURL == url {
            stop()
        } else {
            _ = play(url: url)
        }
    }

    /// Stops any active `.wav` audio preview playback.
    public func stop() {
        audioPlayer?.stop()
        audioPlayer = nil
        playingURL = nil
    }

    /// Reveals the specified `.wav` capture file in macOS Finder.
    public func revealInFinder(url: URL) {
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    /// Stops playback, deletes all captured `.wav` files and `debug_index.json` in `storageDirectory`, and empties `records`.
    public func clearAll() {
        stop()
        let fm = FileManager.default
        for record in records {
            removeRecordFiles(record)
        }
        if let items = try? fm.contentsOfDirectory(at: storageDirectory, includingPropertiesForKeys: nil) {
            for item in items {
                let name = item.lastPathComponent
                if item.pathExtension.lowercased() == "wav"
                    || name == Self.indexFilename
                    || name.hasPrefix(".\(Self.indexFilename).tmp.")
                {
                    if playingURL == item {
                        stop()
                    }
                    try? fm.removeItem(at: item)
                }
            }
        }
        try? fm.removeItem(at: indexFileURL)
        records.removeAll()
        selectedRecordID = nil
    }

    /// Refreshes local CoreML ANE, base `ncnn`, and optional ASR/SLM model bundle availability badges.
    public func refreshModelAvailability(aneRunner: CoreMLANERunner) {
        let coremlReady = CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: aneRunner.modelDirectory)
        isCoreMLBundleInstalled = coremlReady
        if !coremlModelState.isDownloading {
            if coremlReady {
                coremlModelState = .ready(aneRunner.modelDirectory)
            } else if case .failed = coremlModelState {
            } else {
                coremlModelState = .notInstalled
            }
        }
        let resolvedNcnn = aneRunner.ncnnModelsDirectory
        let userNcnnDir = Self.defaultUserNcnnModelsDirectory()

        if !ncnnModelState.isDownloading {
            if let resolvedNcnn,
               CoreMLANERunner.hasCompleteNcnnBundle(at: resolvedNcnn)
                || CoreMLANERunner.hasCompleteNcnnASRBundle(at: resolvedNcnn)
            {
                ncnnModelState = .ready(resolvedNcnn)
            } else if CoreMLANERunner.hasCompleteNcnnBundle(at: userNcnnDir)
                || CoreMLANERunner.hasCompleteNcnnASRBundle(at: userNcnnDir)
            {
                ncnnModelState = .ready(userNcnnDir)
            } else {
                ncnnModelState = .notInstalled
            }
        }

        if !bundleState(for: .baseNcnnComparisonPack).isDownloading {
            switch ncnnModelState {
            case .ready(let url):
                optionalBundleStates[.baseNcnnComparisonPack] = .ready(url)
            case .downloading(let progress):
                optionalBundleStates[.baseNcnnComparisonPack] = .downloading(progress)
            case .failed(let msg):
                optionalBundleStates[.baseNcnnComparisonPack] = .failed(msg)
            case .notInstalled:
                optionalBundleStates[.baseNcnnComparisonPack] = .notInstalled
            }
        }

        let ncnnRoots: [URL] = [resolvedNcnn, userNcnnDir].compactMap { $0 }
        for bundle in [
            DebugDownloadableModelBundle.qwen3Asr0_6BInt8,
            .qwen3Asr1_7BInt8,
            .ncnnQwen35_2BInt8,
            .ncnnQwen35_4BInt8
        ] where !bundleState(for: bundle).isDownloading {
            if let foundRoot = ncnnRoots.first(where: { Self.isOptionalBundleComplete(bundle, inRootDirectory: $0) }) {
                optionalBundleStates[bundle] = .ready(
                    foundRoot.appendingPathComponent(bundle.subdirectoryName, isDirectory: true)
                )
            } else if case .failed = bundleState(for: bundle) {
                continue
            } else {
                optionalBundleStates[bundle] = .notInstalled
            }
        }

        if !bundleState(for: .coremlQwen3_4BAne).isDownloading {
            let userCoreMLRoot = Self.defaultUserCoreMLModelsDirectory()
            if CoreMLANERunner.hasCompleteCoreMLQwen4BBundle(at: aneRunner.modelDirectory) {
                optionalBundleStates[.coremlQwen3_4BAne] = .ready(
                    aneRunner.modelDirectory.appendingPathComponent("qwen3-4b-ane", isDirectory: true)
                )
            } else if CoreMLANERunner.hasCompleteCoreMLQwen4BBundle(at: userCoreMLRoot) {
                optionalBundleStates[.coremlQwen3_4BAne] = .ready(
                    userCoreMLRoot.appendingPathComponent("qwen3-4b-ane", isDirectory: true)
                )
            } else if aneRunner.hasInstalledCoreMLQwenBundle(spec: .qwen3_4b) {
                optionalBundleStates[.coremlQwen3_4BAne] = .ready(
                    userCoreMLRoot.appendingPathComponent("qwen3-4b-ane", isDirectory: true)
                )
            } else if case .failed = bundleState(for: .coremlQwen3_4BAne) {
                return
            } else {
                optionalBundleStates[.coremlQwen3_4BAne] = .notInstalled
            }
        }
    }

    /// Downloads or retries base Apple Silicon CoreML ANE (`SenseVoicePreprocessor`, `SenseVoiceSmall_int8`, and `Silero VAD`) atomically with SHA-256 verification.
    @discardableResult
    public func downloadAndInstallBaseCoreMLModels(
        aneRunner: CoreMLANERunner,
        mirrorBases: [String] = ["https://huggingface.co", "https://hf-mirror.com"],
        destinationDirectory: URL? = nil,
        requireCompleteBundleCheck: Bool = true
    ) async -> Bool {
        if coremlModelState.isDownloading {
            return false
        }
        let targetDir = destinationDirectory ?? aneRunner.modelDirectory
        if requireCompleteBundleCheck && CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: targetDir) {
            isCoreMLBundleInstalled = true
            coremlModelState = .ready(targetDir)
            return true
        }

        coremlModelState = .downloading("Downloading CoreML ANE SenseVoice & Silero VAD…")
        let fm = FileManager.default
        let parentDir = targetDir.deletingLastPathComponent()
        let stageDir = parentDir.appendingPathComponent(".coreml-ane.tmp.\(UUID().uuidString)", isDirectory: true)
        defer {
            try? fm.removeItem(at: stageDir)
        }

        do {
            try fm.createDirectory(at: stageDir, withIntermediateDirectories: true)
            if fm.fileExists(atPath: targetDir.path),
               let existingItems = try? fm.contentsOfDirectory(at: targetDir, includingPropertiesForKeys: nil)
            {
                for item in existingItems {
                    let destItem = stageDir.appendingPathComponent(item.lastPathComponent, isDirectory: false)
                    try? fm.copyItem(at: item, to: destItem)
                }
            }

            let fetchedOK = await VoxFlowCoordinator.downloadCoreMLASRFilesFromHuggingFaceMirrors(
                targetDir: stageDir,
                mirrorBases: mirrorBases,
                requireCompleteBundleCheck: requireCompleteBundleCheck,
                logger: logger
            )
            guard fetchedOK else {
                isCoreMLBundleInstalled = CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: targetDir)
                coremlModelState = .failed("Mirror SHA-256 fetch failed")
                return false
            }

            if fm.fileExists(atPath: targetDir.path) {
                _ = try fm.replaceItemAt(targetDir, withItemAt: stageDir)
            } else {
                try fm.moveItem(at: stageDir, to: targetDir)
            }

            isCoreMLBundleInstalled = CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: targetDir) || !requireCompleteBundleCheck
            coremlModelState = .ready(targetDir)
            if destinationDirectory == nil {
                await aneRunner.warmupModels()
            }
            return true
        } catch {
            isCoreMLBundleInstalled = CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: targetDir)
            coremlModelState = .failed(error.localizedDescription)
            return false
        }
    }

    /// Downloads, verifies SHA-256, and atomically extracts `voxflow-models-ncnn-v0.1.13.tar.gz` into `~/Library/Application Support/VoxFlow/models`.
    @discardableResult
    public func downloadAndInstallNcnnComparisonModels(
        aneRunner: CoreMLANERunner,
        archiveURL: URL = DebugCaptureStore.ncnnArchiveReleaseURL,
        expectedSHA256: String = DebugCaptureStore.ncnnArchiveExpectedSHA256,
        destinationDirectory: URL? = nil,
        completenessCheck: (@Sendable (URL) -> Bool)? = nil
    ) async -> Bool {
        if ncnnModelState.isDownloading {
            return false
        }
        let targetDir = destinationDirectory ?? Self.defaultUserNcnnModelsDirectory()
        let verifyComplete = completenessCheck ?? { dir in
            CoreMLANERunner.hasCompleteNcnnBundle(at: dir)
        }
        if verifyComplete(targetDir) {
            aneRunner.ncnnModelsDirectory = targetDir
            ncnnModelState = .ready(targetDir)
            optionalBundleStates[.baseNcnnComparisonPack] = .ready(targetDir)
            return true
        }

        let archiveName = archiveURL.lastPathComponent.isEmpty
            ? "voxflow-models-ncnn-\(Self.ncnnArchiveFallbackTag).tar.gz"
            : archiveURL.lastPathComponent
        ncnnModelState = .downloading("Downloading \(archiveName)…")
        optionalBundleStates[.baseNcnnComparisonPack] = .downloading("Downloading ncnn Base Pack…")
        let fm = FileManager.default
        let tempWork = fm.temporaryDirectory.appendingPathComponent("vf-ncnn-dl-\(UUID().uuidString)", isDirectory: true)
        defer {
            try? fm.removeItem(at: tempWork)
        }

        do {
            try fm.createDirectory(at: tempWork, withIntermediateDirectories: true)
            let (downloadedFile, response) = try await URLSession.shared.download(from: archiveURL)
            if let http = response as? HTTPURLResponse, http.statusCode != 200 {
                ncnnModelState = .failed("HTTP \(http.statusCode)")
                optionalBundleStates[.baseNcnnComparisonPack] = .failed("HTTP \(http.statusCode)")
                return false
            }
            let stagedArchive = tempWork.appendingPathComponent(archiveName, isDirectory: false)
            try fm.moveItem(at: downloadedFile, to: stagedArchive)

            ncnnModelState = .downloading("Verifying SHA-256 digest…")
            optionalBundleStates[.baseNcnnComparisonPack] = .downloading("Verifying SHA-256 digest…")
            let actualSHA256 = try Self.computeSHA256Hex(forFileAt: stagedArchive)
            var resolvedExpectedSHA = expectedSHA256
            if !archiveURL.isFileURL,
               archiveURL == Self.ncnnArchiveReleaseURL,
               expectedSHA256 == Self.ncnnArchiveExpectedSHA256,
               actualSHA256.caseInsensitiveCompare(expectedSHA256) != .orderedSame
            {
                let sumsURL = archiveURL.deletingLastPathComponent().appendingPathComponent("SHA256SUMS.txt", isDirectory: false)
                if let (sumsData, sumsResp) = try? await URLSession.shared.data(from: sumsURL),
                   (sumsResp as? HTTPURLResponse)?.statusCode == 200,
                   let sumsText = String(data: sumsData, encoding: .utf8),
                   let tagDigest = Self.parseSHA256FromSums(sumsText, assetName: archiveName)
                {
                    resolvedExpectedSHA = tagDigest
                }
            }
            guard actualSHA256.caseInsensitiveCompare(resolvedExpectedSHA) == .orderedSame else {
                ncnnModelState = .failed("SHA-256 mismatch")
                optionalBundleStates[.baseNcnnComparisonPack] = .failed("SHA-256 mismatch")
                return false
            }

            ncnnModelState = .downloading("Extracting ncnn models atomically…")
            optionalBundleStates[.baseNcnnComparisonPack] = .downloading("Extracting ncnn models atomically…")
            let unpackDir = tempWork.appendingPathComponent("unpack", isDirectory: true)
            try fm.createDirectory(at: unpackDir, withIntermediateDirectories: true)

            let unpackOK = try Self.extractTarGz(archiveURL: stagedArchive, into: unpackDir)
            guard unpackOK else {
                ncnnModelState = .failed("tar extraction failed")
                optionalBundleStates[.baseNcnnComparisonPack] = .failed("tar extraction failed")
                return false
            }

            var resolvedStage = unpackDir
            let nestedModels = unpackDir.appendingPathComponent("models", isDirectory: true)
            if !verifyComplete(resolvedStage), fm.fileExists(atPath: nestedModels.path), verifyComplete(nestedModels) {
                resolvedStage = nestedModels
            }
            guard verifyComplete(resolvedStage) else {
                ncnnModelState = .failed("Incomplete model bundle")
                optionalBundleStates[.baseNcnnComparisonPack] = .failed("Incomplete model bundle")
                return false
            }

            let parentDir = targetDir.deletingLastPathComponent()
            try fm.createDirectory(at: parentDir, withIntermediateDirectories: true)
            let atomicStage = parentDir.appendingPathComponent(".models.tmp.\(UUID().uuidString)", isDirectory: true)
            try fm.moveItem(at: resolvedStage, to: atomicStage)
            if fm.fileExists(atPath: targetDir.path) {
                _ = try fm.replaceItemAt(targetDir, withItemAt: atomicStage)
            } else {
                try fm.moveItem(at: atomicStage, to: targetDir)
            }

            aneRunner.ncnnModelsDirectory = targetDir
            ncnnModelState = .ready(targetDir)
            optionalBundleStates[.baseNcnnComparisonPack] = .ready(targetDir)
            return true
        } catch {
            ncnnModelState = .failed(error.localizedDescription)
            optionalBundleStates[.baseNcnnComparisonPack] = .failed(error.localizedDescription)
            return false
        }
    }

    private struct BundleRemoteFileSpec: Sendable {
        let relativePath: String
        let minBytes: Int64
    }

    /// Downloads and atomically installs any `DebugDownloadableModelBundle` (`Qwen3-ASR-0.6B/1.7B`, `CoreML Qwen3-4B ANE`, `ncnn Qwen3.5-2B/4B`, or base `ncnn` archive) using temporary staging directories and atomic filesystem replacement.
    @discardableResult
    public func downloadAndInstallOptionalBundle(
        _ bundle: DebugDownloadableModelBundle,
        aneRunner: CoreMLANERunner,
        mirrorBaseURLs: [URL]? = nil,
        sileroVadSourceURL: URL? = nil,
        destinationRootDirectory: URL? = nil
    ) async -> Bool {
        if bundle == .baseNcnnComparisonPack {
            return await downloadAndInstallNcnnComparisonModels(
                aneRunner: aneRunner,
                archiveURL: mirrorBaseURLs?.first ?? Self.ncnnArchiveReleaseURL,
                destinationDirectory: destinationRootDirectory
            )
        }
        if bundleState(for: bundle).isDownloading {
            return false
        }

        let targetRoot: URL
        if let destinationRootDirectory {
            targetRoot = destinationRootDirectory
        } else if bundle == .coremlQwen3_4BAne {
            targetRoot = Self.defaultUserCoreMLModelsDirectory()
        } else {
            targetRoot = Self.defaultUserNcnnModelsDirectory()
        }

        let finalBundleDir = targetRoot.appendingPathComponent(bundle.subdirectoryName, isDirectory: true)
        if Self.isOptionalBundleComplete(bundle, inRootDirectory: targetRoot) {
            if bundle != .coremlQwen3_4BAne {
                aneRunner.ncnnModelsDirectory = targetRoot
            }
            optionalBundleStates[bundle] = .ready(finalBundleDir)
            return true
        }

        let bases = (mirrorBaseURLs?.isEmpty == false) ? mirrorBaseURLs! : bundle.defaultMirrorBaseURLs
        let fileSpecs = Self.remoteFileSpecs(for: bundle)
        guard !bases.isEmpty, !fileSpecs.isEmpty else {
            optionalBundleStates[bundle] = .failed("No mirror configured")
            return false
        }

        optionalBundleStates[bundle] = .downloading("Downloading \(bundle.shortTitle) (0/\(fileSpecs.count))…")
        let fm = FileManager.default
        let stageBundleDir = targetRoot.appendingPathComponent(
            ".\(bundle.subdirectoryName).tmp.\(UUID().uuidString)",
            isDirectory: true
        )
        defer {
            try? fm.removeItem(at: stageBundleDir)
        }

        do {
            try fm.createDirectory(at: targetRoot, withIntermediateDirectories: true)
            try fm.createDirectory(at: stageBundleDir, withIntermediateDirectories: true)

            if bundle.requiresSileroVad && !Self.hasCompleteSileroVad(in: targetRoot) {
                optionalBundleStates[bundle] = .downloading("Installing Silero VAD…")
                let vadOK = try await Self.ensureSileroVadInstalled(
                    intoRootDirectory: targetRoot,
                    explicitSourceURL: sileroVadSourceURL,
                    fallbackExistingModelsDir: aneRunner.ncnnModelsDirectory,
                    mirrorBases: bases
                )
                guard vadOK else {
                    optionalBundleStates[bundle] = .failed("Silero VAD fetch failed")
                    return false
                }
            }

            let allowFixtureSize = bases.allSatisfy(\.isFileURL)
            let needs17BDecoderRepair = (bundle == .qwen3Asr1_7BInt8) && !allowFixtureSize
            var shouldRepairQuantize17B = false

            for (idx, spec) in fileSpecs.enumerated() {
                optionalBundleStates[bundle] = .downloading(
                    "Downloading \(bundle.shortTitle) (\(idx + 1)/\(fileSpecs.count))…"
                )
                let stagedDest = stageBundleDir.appendingPathComponent(spec.relativePath, isDirectory: false)
                try fm.createDirectory(at: stagedDest.deletingLastPathComponent(), withIntermediateDirectories: true)

                let is17BDecoderFile = needs17BDecoderRepair
                    && (spec.relativePath == "qwen3_asr_decoder.ncnn.param"
                        || spec.relativePath == "qwen3_asr_decoder.ncnn.bin")
                let existingInstalledFile = finalBundleDir.appendingPathComponent(spec.relativePath, isDirectory: false)
                let minRequiredBytes: Int64 = allowFixtureSize ? 1 : spec.minBytes

                if Self.isValidDownloadedModelFile(at: existingInstalledFile, minBytes: minRequiredBytes),
                   (!is17BDecoderFile
                    || Self.hasRepairedQwen3Asr1_7BDecoderTail(
                        at: finalBundleDir.appendingPathComponent("qwen3_asr_decoder.ncnn.bin", isDirectory: false)
                    ))
                {
                    try fm.copyItem(at: existingInstalledFile, to: stagedDest)
                    continue
                }

                if is17BDecoderFile {
                    shouldRepairQuantize17B = true
                    continue
                }

                var fetchedFile = false
                for base in bases {
                    let remoteURL = base.appendingPathComponent(spec.relativePath, isDirectory: false)
                    guard let (tmpFile, response) = try? await URLSession.shared.download(from: remoteURL) else {
                        continue
                    }
                    let statusOK = (response as? HTTPURLResponse).map { $0.statusCode == 200 } ?? remoteURL.isFileURL
                    let effectiveMin: Int64 = remoteURL.isFileURL ? 1 : spec.minBytes
                    guard statusOK,
                          Self.isValidDownloadedModelFile(at: tmpFile, minBytes: effectiveMin)
                    else {
                        try? fm.removeItem(at: tmpFile)
                        continue
                    }
                    let partURL = stagedDest.appendingPathExtension("part.\(UUID().uuidString)")
                    try? fm.removeItem(at: partURL)
                    try fm.moveItem(at: tmpFile, to: partURL)
                    if fm.fileExists(atPath: stagedDest.path) {
                        _ = try fm.replaceItemAt(stagedDest, withItemAt: partURL)
                    } else {
                        try fm.moveItem(at: partURL, to: stagedDest)
                    }
                    fetchedFile = true
                    break
                }

                guard fetchedFile else {
                    optionalBundleStates[bundle] = .failed("Missing \(spec.relativePath)")
                    return false
                }
            }

            if shouldRepairQuantize17B {
                // Tencent/ncnn tools/modelwriter.h:692 signed-int32 ftell(bp) alignment overflow inserts a 1-byte pad at offset 2164644448 (>2 GiB), corrupting upstream ncnn_modelzoo qwen3_asr_1.7b_int8/qwen3_asr_decoder.ncnn.bin past gemm_151; fetch clean BF16 source and repair-quantize locally.
                optionalBundleStates[bundle] = .downloading("Quantizing \(bundle.shortTitle) clean BF16 -> INT8…")
                let bf16ParamStage = stageBundleDir.appendingPathComponent(".bf16_decoder.ncnn.param", isDirectory: false)
                let bf16BinStage = stageBundleDir.appendingPathComponent(".bf16_decoder.ncnn.bin", isDirectory: false)
                defer {
                    try? fm.removeItem(at: bf16ParamStage)
                    try? fm.removeItem(at: bf16BinStage)
                }

                var fetchedBf16 = false
                for base in bases {
                    let bf16Base = base.deletingLastPathComponent().appendingPathComponent("qwen3_asr_1.7b", isDirectory: true)
                    let pURL = bf16Base.appendingPathComponent("qwen3_asr_decoder.ncnn.param", isDirectory: false)
                    let bURL = bf16Base.appendingPathComponent("qwen3_asr_decoder.ncnn.bin", isDirectory: false)
                    guard let (tmpP, respP) = try? await URLSession.shared.download(from: pURL),
                          ((respP as? HTTPURLResponse)?.statusCode == 200 || pURL.isFileURL),
                          Self.isValidDownloadedModelFile(at: tmpP, minBytes: 50_000)
                    else {
                        continue
                    }
                    try? fm.removeItem(at: bf16ParamStage)
                    try fm.moveItem(at: tmpP, to: bf16ParamStage)

                    guard let (tmpB, respB) = try? await URLSession.shared.download(from: bURL),
                          ((respB as? HTTPURLResponse)?.statusCode == 200 || bURL.isFileURL),
                          Self.isValidDownloadedModelFile(at: tmpB, minBytes: 2_700_000_000)
                    else {
                        try? fm.removeItem(at: bf16ParamStage)
                        continue
                    }
                    try? fm.removeItem(at: bf16BinStage)
                    try fm.moveItem(at: tmpB, to: bf16BinStage)
                    fetchedBf16 = true
                    break
                }

                guard fetchedBf16 else {
                    optionalBundleStates[bundle] = .failed("Missing BF16 qwen3_asr_1.7b decoder")
                    return false
                }

                let outParamURL = stageBundleDir.appendingPathComponent("qwen3_asr_decoder.ncnn.param", isDirectory: false)
                let outBinURL = stageBundleDir.appendingPathComponent("qwen3_asr_decoder.ncnn.bin", isDirectory: false)
                let quantizedOK = await Task.detached(priority: .userInitiated) {
                    VoxCoreSession.quantizeBf16DecoderToWq801(
                        inParamURL: bf16ParamStage,
                        inBinURL: bf16BinStage,
                        outParamURL: outParamURL,
                        outBinURL: outBinURL
                    )
                }.value
                guard quantizedOK,
                      Self.hasRepairedQwen3Asr1_7BDecoderTail(at: outBinURL)
                else {
                    optionalBundleStates[bundle] = .failed("BF16->INT8 decoder repair failed")
                    return false
                }
            }

            for spec in fileSpecs {
                let stagedFile = stageBundleDir.appendingPathComponent(spec.relativePath, isDirectory: false)
                guard Self.isValidDownloadedModelFile(at: stagedFile, minBytes: 1) else {
                    optionalBundleStates[bundle] = .failed("Incomplete staged files")
                    return false
                }
            }

            if fm.fileExists(atPath: finalBundleDir.path) {
                _ = try fm.replaceItemAt(finalBundleDir, withItemAt: stageBundleDir)
            } else {
                try fm.moveItem(at: stageBundleDir, to: finalBundleDir)
            }

            guard Self.isOptionalBundleComplete(bundle, inRootDirectory: targetRoot) else {
                optionalBundleStates[bundle] = .failed("Bundle verification failed")
                return false
            }

            if bundle != .coremlQwen3_4BAne {
                if destinationRootDirectory != nil || aneRunner.ncnnModelsDirectory == nil {
                    aneRunner.ncnnModelsDirectory = targetRoot
                }
            }
            optionalBundleStates[bundle] = .ready(finalBundleDir)
            return true
        } catch {
            optionalBundleStates[bundle] = .failed(error.localizedDescription)
            return false
        }
    }

    nonisolated internal static func isOptionalBundleComplete(
        _ bundle: DebugDownloadableModelBundle,
        inRootDirectory rootDir: URL
    ) -> Bool {
        switch bundle {
        case .baseNcnnComparisonPack:
            return CoreMLANERunner.hasCompleteNcnnBundle(at: rootDir)
                || CoreMLANERunner.hasCompleteNcnnASRBundle(at: rootDir)
        case .qwen3Asr0_6BInt8:
            return CoreMLANERunner.hasCompleteQwen3AsrBundle(at: rootDir, subdir: bundle.subdirectoryName)
        case .qwen3Asr1_7BInt8:
            guard CoreMLANERunner.hasCompleteQwen3AsrBundle(at: rootDir, subdir: bundle.subdirectoryName) else {
                return false
            }
            let decURL = rootDir
                .appendingPathComponent(bundle.subdirectoryName, isDirectory: true)
                .appendingPathComponent("qwen3_asr_decoder.ncnn.bin", isDirectory: false)
            if let attrs = try? FileManager.default.attributesOfItem(atPath: decURL.path),
               let sz = attrs[.size] as? NSNumber,
               sz.int64Value >= 1_000_000_000
            {
                return hasRepairedQwen3Asr1_7BDecoderTail(at: decURL)
            }
            return true
        case .coremlQwen3_4BAne:
            return CoreMLANERunner.hasCompleteCoreMLQwen4BBundle(at: rootDir)
        case .ncnnQwen35_2BInt8, .ncnnQwen35_4BInt8:
            return CoreMLANERunner.hasCompleteNcnnSlmBundle(at: rootDir, subdir: bundle.subdirectoryName)
        }
    }

    nonisolated private static func remoteFileSpecs(
        for bundle: DebugDownloadableModelBundle
    ) -> [BundleRemoteFileSpec] {
        switch bundle {
        case .baseNcnnComparisonPack:
            return []
        case .qwen3Asr0_6BInt8:
            return [
                BundleRemoteFileSpec(relativePath: "model.json", minBytes: 1_000),
                BundleRemoteFileSpec(relativePath: "vocab.txt", minBytes: 1_400_000),
                BundleRemoteFileSpec(relativePath: "merges.txt", minBytes: 1_500_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_mel.ncnn.param", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_mel.ncnn.bin", minBytes: 40_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_conv.ncnn.param", minBytes: 500),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_conv.ncnn.bin", minBytes: 20_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_encoder.ncnn.param", minBytes: 10_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_encoder.ncnn.bin", minBytes: 300_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_text_embed.ncnn.param", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_text_embed.ncnn.bin", minBytes: 300_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_decoder.ncnn.param", minBytes: 50_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_decoder.ncnn.bin", minBytes: 450_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_lm_head.ncnn.param", minBytes: 100)
            ]
        case .qwen3Asr1_7BInt8:
            return [
                BundleRemoteFileSpec(relativePath: "model.json", minBytes: 1_000),
                BundleRemoteFileSpec(relativePath: "vocab.txt", minBytes: 1_400_000),
                BundleRemoteFileSpec(relativePath: "merges.txt", minBytes: 1_500_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_mel.ncnn.param", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_mel.ncnn.bin", minBytes: 40_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_conv.ncnn.param", minBytes: 500),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_conv.ncnn.bin", minBytes: 22_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_encoder.ncnn.param", minBytes: 15_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_audio_encoder.ncnn.bin", minBytes: 550_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_text_embed.ncnn.param", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_text_embed.ncnn.bin", minBytes: 580_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_decoder.ncnn.param", minBytes: 50_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_decoder.ncnn.bin", minBytes: 1_400_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3_asr_lm_head.ncnn.param", minBytes: 100)
            ]
        case .coremlQwen3_4BAne:
            var specs: [BundleRemoteFileSpec] = [
                BundleRemoteFileSpec(relativePath: "meta.yaml", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "tokenizer_config.json", minBytes: 500),
                BundleRemoteFileSpec(relativePath: "vocab.json", minBytes: 2_000_000),
                BundleRemoteFileSpec(relativePath: "merges.txt", minBytes: 1_500_000)
            ]
            let chunks: [(String, Int64, Int64)] = [
                ("qwen_embeddings.mlmodelc", 700_000_000, 500),
                ("qwen_FFN_PF_lut4_chunk_01of02.mlmodelc", 900_000_000, 500_000),
                ("qwen_FFN_PF_lut4_chunk_02of02.mlmodelc", 900_000_000, 500_000),
                ("qwen_lm_head_lut8.mlmodelc", 350_000_000, 5_000)
            ]
            for (bundleName, minWeightBytes, minMilBytes) in chunks {
                specs.append(BundleRemoteFileSpec(relativePath: "\(bundleName)/coremldata.bin", minBytes: 100))
                specs.append(BundleRemoteFileSpec(relativePath: "\(bundleName)/metadata.json", minBytes: 300))
                specs.append(BundleRemoteFileSpec(relativePath: "\(bundleName)/model.mil", minBytes: minMilBytes))
                specs.append(BundleRemoteFileSpec(relativePath: "\(bundleName)/analytics/coremldata.bin", minBytes: 16))
                specs.append(BundleRemoteFileSpec(relativePath: "\(bundleName)/weights/weight.bin", minBytes: minWeightBytes))
            }
            return specs
        case .ncnnQwen35_2BInt8:
            return [
                BundleRemoteFileSpec(relativePath: "model.json", minBytes: 1_000),
                BundleRemoteFileSpec(relativePath: "vocab.txt", minBytes: 2_800_000),
                BundleRemoteFileSpec(relativePath: "merges.txt", minBytes: 3_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_2b_embed_token.ncnn.param", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "qwen3.5_2b_embed_token.ncnn.bin", minBytes: 950_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_2b_decoder.ncnn.param", minBytes: 40_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_2b_decoder.ncnn.bin", minBytes: 1_350_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_2b_proj_out.ncnn.param", minBytes: 100)
            ]
        case .ncnnQwen35_4BInt8:
            return [
                BundleRemoteFileSpec(relativePath: "model.json", minBytes: 1_000),
                BundleRemoteFileSpec(relativePath: "vocab.txt", minBytes: 2_800_000),
                BundleRemoteFileSpec(relativePath: "merges.txt", minBytes: 3_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_4b_embed_token.ncnn.param", minBytes: 100),
                BundleRemoteFileSpec(relativePath: "qwen3.5_4b_embed_token.ncnn.bin", minBytes: 1_150_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_4b_decoder.ncnn.param", minBytes: 50_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_4b_decoder.ncnn.bin", minBytes: 3_500_000_000),
                BundleRemoteFileSpec(relativePath: "qwen3.5_4b_proj_out.ncnn.param", minBytes: 100)
            ]
        }
    }

    nonisolated private static let repairedQwen3Asr1_7BDecoderTail16: [UInt8] = [
        0x00, 0x00, 0x17, 0x40, 0x00, 0x00, 0x1A, 0x40,
        0x00, 0x00, 0x18, 0x40, 0x00, 0x00, 0x0F, 0x40
    ]

    nonisolated internal static func hasRepairedQwen3Asr1_7BDecoderTail(at url: URL) -> Bool {
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
              let sz = attrs[.size] as? NSNumber,
              sz.uint64Value == 1_497_862_144,
              let handle = try? FileHandle(forReadingFrom: url)
        else {
            return false
        }
        defer { try? handle.close() }
        do {
            try handle.seek(toOffset: 1_497_862_144 - 16)
            guard let data = try handle.read(upToCount: 16), data.count == 16 else {
                return false
            }
            return Array(data) == repairedQwen3Asr1_7BDecoderTail16
        } catch {
            return false
        }
    }

    nonisolated private static func isValidDownloadedModelFile(at url: URL, minBytes: Int64) -> Bool {
        let fm = FileManager.default
        guard let attrs = try? fm.attributesOfItem(atPath: url.path),
              let size = attrs[.size] as? NSNumber,
              size.int64Value >= max(1, minBytes)
        else {
            return false
        }
        guard let handle = try? FileHandle(forReadingFrom: url) else {
            return false
        }
        defer { try? handle.close() }
        if let prefixData = try? handle.read(upToCount: 64),
           let prefixStr = String(data: prefixData, encoding: .utf8)?
               .trimmingCharacters(in: .whitespacesAndNewlines)
               .lowercased()
        {
            if prefixStr.hasPrefix("<!doctype html") || prefixStr.hasPrefix("<html") {
                return false
            }
        }
        return true
    }

    nonisolated private static func hasCompleteSileroVad(in rootDirectory: URL) -> Bool {
        isValidDownloadedModelFile(
            at: rootDirectory.appendingPathComponent("silero-vad/silero.ncnn.param", isDirectory: false),
            minBytes: 1
        ) && isValidDownloadedModelFile(
            at: rootDirectory.appendingPathComponent("silero-vad/silero.ncnn.bin", isDirectory: false),
            minBytes: 1
        )
    }

    nonisolated private static func ensureSileroVadInstalled(
        intoRootDirectory rootDir: URL,
        explicitSourceURL: URL?,
        fallbackExistingModelsDir: URL?,
        mirrorBases: [URL]
    ) async throws -> Bool {
        if hasCompleteSileroVad(in: rootDir) {
            return true
        }
        let fm = FileManager.default
        let destVadDir = rootDir.appendingPathComponent("silero-vad", isDirectory: true)
        let stageVadDir = rootDir.appendingPathComponent(".silero-vad.tmp.\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: stageVadDir) }

        func stageFromLocalDirectory(_ srcDir: URL) throws -> Bool {
            let srcParam = srcDir.appendingPathComponent("silero.ncnn.param", isDirectory: false)
            let srcBin = srcDir.appendingPathComponent("silero.ncnn.bin", isDirectory: false)
            guard isValidDownloadedModelFile(at: srcParam, minBytes: 1),
                  isValidDownloadedModelFile(at: srcBin, minBytes: 1)
            else {
                return false
            }
            try fm.createDirectory(at: stageVadDir, withIntermediateDirectories: true)
            try fm.copyItem(at: srcParam, to: stageVadDir.appendingPathComponent("silero.ncnn.param"))
            try fm.copyItem(at: srcBin, to: stageVadDir.appendingPathComponent("silero.ncnn.bin"))
            if fm.fileExists(atPath: destVadDir.path) {
                _ = try fm.replaceItemAt(destVadDir, withItemAt: stageVadDir)
            } else {
                try fm.moveItem(at: stageVadDir, to: destVadDir)
            }
            return hasCompleteSileroVad(in: rootDir)
        }

        if let explicitSourceURL, explicitSourceURL.isFileURL {
            var isDir: ObjCBool = false
            if fm.fileExists(atPath: explicitSourceURL.path, isDirectory: &isDir), isDir.boolValue {
                return try stageFromLocalDirectory(explicitSourceURL)
            }
        }

        for base in mirrorBases where base.isFileURL {
            let siblingVad = base.deletingLastPathComponent().appendingPathComponent("silero-vad", isDirectory: true)
            if (try? stageFromLocalDirectory(siblingVad)) == true {
                return true
            }
        }

        if explicitSourceURL == nil,
           let existingRoot = fallbackExistingModelsDir,
           (try? stageFromLocalDirectory(existingRoot.appendingPathComponent("silero-vad", isDirectory: true))) == true
        {
            return true
        }

        let archiveURL = explicitSourceURL ?? sileroVadArchiveURL
        let tempArchiveWork = fm.temporaryDirectory.appendingPathComponent("vf-vad-dl-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: tempArchiveWork) }
        try fm.createDirectory(at: tempArchiveWork, withIntermediateDirectories: true)

        let (downloadedTmp, response) = try await URLSession.shared.download(from: archiveURL)
        if let http = response as? HTTPURLResponse, http.statusCode != 200 {
            return false
        }
        let archiveFile = tempArchiveWork.appendingPathComponent(archiveURL.lastPathComponent, isDirectory: false)
        try fm.moveItem(at: downloadedTmp, to: archiveFile)

        let unpackDir = tempArchiveWork.appendingPathComponent("unpack", isDirectory: true)
        try fm.createDirectory(at: unpackDir, withIntermediateDirectories: true)
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        proc.arguments = ["-xf", archiveFile.path, "-C", unpackDir.path]
        try proc.run()
        proc.waitUntilExit()
        guard proc.terminationStatus == 0 else {
            return false
        }

        if try stageFromLocalDirectory(unpackDir) {
            return true
        }
        if let subdirs = try? fm.contentsOfDirectory(at: unpackDir, includingPropertiesForKeys: nil) {
            for sub in subdirs where (try? stageFromLocalDirectory(sub)) == true {
                return true
            }
        }
        return false
    }

    /// Writes `16 kHz` mono `Float` samples (`[-1.0, 1.0]`) atomically as a standard 16-bit little-endian RIFF PCM `.wav` file.
    public nonisolated static func writePCM16Mono16kWAV(
        samples: [Float],
        to destinationURL: URL
    ) throws {
        let fm = FileManager.default
        let parentDir = destinationURL.deletingLastPathComponent()
        try fm.createDirectory(at: parentDir, withIntermediateDirectories: true)

        let dataByteCount = samples.count * MemoryLayout<Int16>.size
        let riffChunkSize = UInt32(36 + dataByteCount)
        let sampleRate = nominalSampleRateHz
        let byteRate = sampleRate * 2
        let blockAlign: UInt16 = 2
        let bitsPerSample: UInt16 = 16

        var wavData = Data(capacity: 44 + dataByteCount)
        wavData.append(contentsOf: [0x52, 0x49, 0x46, 0x46])
        appendUInt32LE(riffChunkSize, to: &wavData)
        wavData.append(contentsOf: [0x57, 0x41, 0x56, 0x45])

        wavData.append(contentsOf: [0x66, 0x6D, 0x74, 0x20])
        appendUInt32LE(16, to: &wavData)
        appendUInt16LE(1, to: &wavData)
        appendUInt16LE(1, to: &wavData)
        appendUInt32LE(sampleRate, to: &wavData)
        appendUInt32LE(byteRate, to: &wavData)
        appendUInt16LE(blockAlign, to: &wavData)
        appendUInt16LE(bitsPerSample, to: &wavData)

        wavData.append(contentsOf: [0x64, 0x61, 0x74, 0x61])
        appendUInt32LE(UInt32(dataByteCount), to: &wavData)

        for sample in samples {
            let finite = sample.isFinite ? sample : 0.0
            let clamped = min(1.0, max(-1.0, finite))
            let scaled = Int32((clamped * 32_767.0).rounded())
            let pcm16 = Int16(clamping: scaled)
            appendInt16LE(pcm16, to: &wavData)
        }

        let tempURL = parentDir.appendingPathComponent(".tmp-\(UUID().uuidString).wav", isDirectory: false)
        do {
            try wavData.write(to: tempURL, options: .withoutOverwriting)
            if fm.fileExists(atPath: destinationURL.path) {
                _ = try fm.replaceItemAt(destinationURL, withItemAt: tempURL)
            } else {
                try fm.moveItem(at: tempURL, to: destinationURL)
            }
        } catch {
            try? fm.removeItem(at: tempURL)
            throw error
        }
    }

    /// Reads a RIFF WAVE file and returns normalized `16 kHz` mono `Float` samples in `[-1.0, 1.0]`.
    public nonisolated static func readPCM16Mono16kWAV(from sourceURL: URL) throws -> [Float] {
        let data = try Data(contentsOf: sourceURL)
        guard data.count >= 44,
              readFourCC(data, offset: 0) == "RIFF",
              readFourCC(data, offset: 8) == "WAVE"
        else {
            throw DebugWavIOError.invalidRIFFHeader
        }

        var audioFormat: UInt16 = 0
        var numChannels: UInt16 = 0
        var sampleRate: UInt32 = 0
        var bitsPerSample: UInt16 = 0
        var foundFmt = false
        var pcmPayloadRange: Range<Int>?

        var offset = 12
        while offset + 8 <= data.count {
            let chunkID = readFourCC(data, offset: offset)
            let chunkSize = Int(readUInt32LE(data, offset: offset + 4))
            let bodyStart = offset + 8
            let clampedEnd = min(data.count, bodyStart + max(0, chunkSize))

            if chunkID == "fmt " && (clampedEnd - bodyStart) >= 16 {
                audioFormat = readUInt16LE(data, offset: bodyStart)
                numChannels = readUInt16LE(data, offset: bodyStart + 2)
                sampleRate = readUInt32LE(data, offset: bodyStart + 4)
                bitsPerSample = readUInt16LE(data, offset: bodyStart + 14)
                foundFmt = true
            } else if chunkID == "data" {
                pcmPayloadRange = bodyStart..<clampedEnd
                if foundFmt {
                    break
                }
            }

            let paddedAdvance = chunkSize + (chunkSize % 2)
            if paddedAdvance < 0 || bodyStart + paddedAdvance <= offset {
                break
            }
            offset = bodyStart + paddedAdvance
        }

        guard foundFmt, let payloadRange = pcmPayloadRange else {
            throw DebugWavIOError.missingFmtOrDataChunk
        }
        guard numChannels >= 1 else {
            throw DebugWavIOError.invalidChannelCount(numChannels)
        }

        let channels = Int(numChannels)
        var monoSamples: [Float] = []

        if audioFormat == 1 && bitsPerSample == 16 {
            let bytesPerFrame = 2 * channels
            let frameCount = payloadRange.count / bytesPerFrame
            monoSamples.reserveCapacity(frameCount)
            data.withUnsafeBytes { rawBuf in
                guard let base = rawBuf.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return }
                for frame in 0..<frameCount {
                    let frameOffset = payloadRange.lowerBound + frame * bytesPerFrame
                    var acc: Float = 0.0
                    for ch in 0..<channels {
                        let lo = UInt16(base[frameOffset + ch * 2])
                        let hi = UInt16(base[frameOffset + ch * 2 + 1]) << 8
                        let sample16 = Int16(bitPattern: lo | hi)
                        acc += Float(sample16) / 32_767.0
                    }
                    monoSamples.append(min(1.0, max(-1.0, acc / Float(channels))))
                }
            }
        } else if audioFormat == 3 && bitsPerSample == 32 {
            let bytesPerFrame = 4 * channels
            let frameCount = payloadRange.count / bytesPerFrame
            monoSamples.reserveCapacity(frameCount)
            data.withUnsafeBytes { rawBuf in
                guard let base = rawBuf.baseAddress?.assumingMemoryBound(to: UInt8.self) else { return }
                for frame in 0..<frameCount {
                    let frameOffset = payloadRange.lowerBound + frame * bytesPerFrame
                    var acc: Float = 0.0
                    for ch in 0..<channels {
                        let b0 = UInt32(base[frameOffset + ch * 4])
                        let b1 = UInt32(base[frameOffset + ch * 4 + 1]) << 8
                        let b2 = UInt32(base[frameOffset + ch * 4 + 2]) << 16
                        let b3 = UInt32(base[frameOffset + ch * 4 + 3]) << 24
                        let sampleF32 = Float(bitPattern: b0 | b1 | b2 | b3)
                        acc += sampleF32.isFinite ? sampleF32 : 0.0
                    }
                    monoSamples.append(min(1.0, max(-1.0, acc / Float(channels))))
                }
            }
        } else {
            throw DebugWavIOError.unsupportedAudioFormat(audioFormat)
        }

        if sampleRate == nominalSampleRateHz || sampleRate == 0 || monoSamples.count <= 1 {
            return monoSamples
        }

        let ratio = Double(sampleRate) / Double(nominalSampleRateHz)
        let outCount = max(1, Int((Double(monoSamples.count) / ratio).rounded()))
        var resampled = [Float](repeating: 0.0, count: outCount)
        for idx in 0..<outCount {
            let srcPos = Double(idx) * ratio
            let lo = min(Int(srcPos), monoSamples.count - 1)
            let hi = min(lo + 1, monoSamples.count - 1)
            let frac = Float(srcPos - Double(lo))
            resampled[idx] = monoSamples[lo] * (1.0 - frac) + monoSamples[hi] * frac
        }
        return resampled
    }

    private func evictOverflowRecordsIfNeeded() {
        while records.count > Self.maxRetainedRecords {
            let evicted = records.removeLast()
            if playingURL == evicted.pipelineWavURL || (evicted.beanRawWavURL != nil && playingURL == evicted.beanRawWavURL) {
                stop()
            }
            removeRecordFiles(evicted)
            if selectedRecordID == evicted.id {
                selectedRecordID = records.first?.id
            }
        }
    }

    private func loadPersistedIndexIfAvailable() {
        let fm = FileManager.default
        let targetURL = indexFileURL
        guard fm.fileExists(atPath: targetURL.path),
              let data = try? Data(contentsOf: targetURL)
        else {
            return
        }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601

        var loadedRecords: [DebugUtteranceRecord] = []
        var loadedSelectedID: UUID?
        if let envelope = try? decoder.decode(DebugCaptureIndexEnvelope.self, from: data) {
            loadedRecords = envelope.records
            loadedSelectedID = envelope.selectedRecordID
        } else if let plain = try? JSONDecoder().decode(DebugCaptureIndexEnvelope.self, from: data) {
            loadedRecords = plain.records
            loadedSelectedID = plain.selectedRecordID
        } else if let bare = try? decoder.decode([DebugUtteranceRecord].self, from: data) {
            loadedRecords = bare
        }

        var normalized: [DebugUtteranceRecord] = []
        var maxSeenMs: UInt64 = lastIssuedTimestampMs
        for var rec in loadedRecords where !rec.isSecureField {
            let rebasedPipeline = storageDirectory.appendingPathComponent(rec.pipelineWavURL.lastPathComponent, isDirectory: false)
            if fm.fileExists(atPath: rebasedPipeline.path) {
                rec.pipelineWavURL = rebasedPipeline
            }
            if let rawBean = rec.beanRawWavURL {
                let rebasedBean = storageDirectory.appendingPathComponent(rawBean.lastPathComponent, isDirectory: false)
                if fm.fileExists(atPath: rebasedBean.path) {
                    rec.beanRawWavURL = rebasedBean
                }
            }
            let tsMs = UInt64(max(0.0, rec.capturedAt.timeIntervalSince1970 * 1_000.0))
            if tsMs > maxSeenMs {
                maxSeenMs = tsMs
            }
            normalized.append(rec)
            if normalized.count >= Self.maxRetainedRecords {
                break
            }
        }

        self.lastIssuedTimestampMs = maxSeenMs
        self.records = normalized
        if let sel = loadedSelectedID, normalized.contains(where: { $0.id == sel }) {
            self.selectedRecordID = sel
        } else {
            self.selectedRecordID = normalized.first?.id
        }
    }

    /// Atomically persists `debug_index.json` with `0600` permissions inside `storageDirectory`.
    public func persistIndexAtomically() {
        let safeRecords = Array(records.filter { !$0.isSecureField }.prefix(Self.maxRetainedRecords))
        let fm = FileManager.default
        let targetURL = indexFileURL
        if safeRecords.isEmpty && !fm.fileExists(atPath: targetURL.path) {
            return
        }
        do {
            try fm.createDirectory(at: storageDirectory, withIntermediateDirectories: true)
            _ = Darwin.chmod(storageDirectory.path, mode_t(0o700))

            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            encoder.dateEncodingStrategy = .iso8601
            var payload = try encoder.encode(
                DebugCaptureIndexEnvelope(
                    schemaVersion: 1,
                    selectedRecordID: selectedRecordID,
                    records: safeRecords
                )
            )
            payload.append(0x0A)

            let tmpURL = storageDirectory.appendingPathComponent(
                ".\(Self.indexFilename).tmp.\(UUID().uuidString)",
                isDirectory: false
            )
            let fd = Darwin.open(
                tmpURL.path,
                O_WRONLY | O_CREAT | O_EXCL,
                mode_t(0o600)
            )
            guard fd >= 0 else {
                return
            }
            let wroteAll: Bool = payload.withUnsafeBytes { rawBuf in
                guard let base = rawBuf.baseAddress else { return true }
                var remaining = rawBuf.count
                var offset = 0
                while remaining > 0 {
                    let n = Darwin.write(fd, base.advanced(by: offset), remaining)
                    if n <= 0 {
                        return false
                    }
                    offset += n
                    remaining -= n
                }
                return true
            }
            _ = Darwin.fchmod(fd, mode_t(0o600))
            _ = Darwin.fsync(fd)
            _ = Darwin.close(fd)

            guard wroteAll else {
                try? fm.removeItem(at: tmpURL)
                return
            }
            if Darwin.rename(tmpURL.path, targetURL.path) != 0 {
                try? fm.removeItem(at: tmpURL)
                return
            }
            _ = Darwin.chmod(targetURL.path, mode_t(0o600))
        } catch {
            logger.error("Failed persisting debug_index.json: \(error.localizedDescription, privacy: .public)")
        }
    }

    nonisolated private static func parseSHA256FromSums(_ sumsText: String, assetName: String) -> String? {
        for rawLine in sumsText.split(whereSeparator: \.isNewline) {
            let parts = rawLine.split(whereSeparator: \.isWhitespace)
            guard parts.count >= 2 else { continue }
            let token = parts[1].hasPrefix("*") ? String(parts[1].dropFirst()) : String(parts[1])
            if token == assetName {
                return String(parts[0])
            }
        }
        return nil
    }

    private func removeRecordFiles(_ record: DebugUtteranceRecord) {
        let fm = FileManager.default
        try? fm.removeItem(at: record.pipelineWavURL)
        if let rawURL = record.beanRawWavURL {
            try? fm.removeItem(at: rawURL)
        }
    }

    nonisolated private static func computeSHA256Hex(forFileAt url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer {
            try? handle.close()
        }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 1_048_576), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
        let digest = hasher.finalize()
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    nonisolated private static func extractTarGz(archiveURL: URL, into destinationDir: URL) throws -> Bool {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        proc.arguments = ["-xzf", archiveURL.path, "-C", destinationDir.path]
        try proc.run()
        proc.waitUntilExit()
        return proc.terminationStatus == 0
    }

    nonisolated private static func appendUInt16LE(_ value: UInt16, to data: inout Data) {
        var le = value.littleEndian
        withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
    }

    nonisolated private static func appendInt16LE(_ value: Int16, to data: inout Data) {
        var le = value.littleEndian
        withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
    }

    nonisolated private static func appendUInt32LE(_ value: UInt32, to data: inout Data) {
        var le = value.littleEndian
        withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
    }

    nonisolated private static func readFourCC(_ data: Data, offset: Int) -> String {
        guard offset >= 0, offset + 4 <= data.count else { return "" }
        return String(decoding: data[offset..<(offset + 4)], as: UTF8.self)
    }

    nonisolated private static func readUInt16LE(_ data: Data, offset: Int) -> UInt16 {
        guard offset >= 0, offset + 2 <= data.count else { return 0 }
        return UInt16(data[offset]) | (UInt16(data[offset + 1]) << 8)
    }

    nonisolated private static func readUInt32LE(_ data: Data, offset: Int) -> UInt32 {
        guard offset >= 0, offset + 4 <= data.count else { return 0 }
        return UInt32(data[offset])
            | (UInt32(data[offset + 1]) << 8)
            | (UInt32(data[offset + 2]) << 16)
            | (UInt32(data[offset + 3]) << 24)
    }
}
