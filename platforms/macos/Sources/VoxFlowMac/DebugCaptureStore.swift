@preconcurrency import AVFoundation
import AppKit
import CoreMLANEBridge
import CryptoKit
import Foundation
import Observation
import RustCoreBridge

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

/// Result of re-running a captured `.wav` utterance under an explicit ASR model and Qwen3-0.6B configuration.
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

/// Immutable capture record pairing saved `16 kHz` WAV artifacts with stage transcripts, latencies, and A/B comparison runs.
public struct DebugUtteranceRecord: Identifiable, Sendable, Codable, Equatable {
    public let id: UUID
    public let sessionID: UInt64
    public let capturedAt: Date
    public let source: DebugAudioCaptureSource
    public let appName: String
    public let appBundleID: String
    public let contextProfile: VoxContextProfileTag
    public let selectedText: String
    public let durationSeconds: Double
    public let pipelineSampleCount: Int
    public let beanRawSampleCount: Int
    public let pipelineWavURL: URL
    public let beanRawWavURL: URL?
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

    /// True when an unconditioned Anker Bean Opus-decoded raw WAV was captured alongside the conditioned pipeline WAV.
    public var hasBeanRawWav: Bool {
        beanRawWavURL != nil
    }
}

private final class AudioPlayerFinishRelay: NSObject, AVAudioPlayerDelegate, @unchecked Sendable {
    var onFinished: (@Sendable () -> Void)?

    func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        onFinished?()
    }

    func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        onFinished?()
    }
}

/// Bounded 20-utterance diagnostic store managing `16 kHz` PCM16 WAV artifacts, `Password Shield` zero-logging enforcement, inline audio playback, and SHA-256-verified `ncnn` model installation.
@Observable
@MainActor
public final class DebugCaptureStore {
    public nonisolated static let maxRetainedRecords = 20
    public nonisolated static let nominalSampleRateHz: UInt32 = 16_000
    public nonisolated static let ncnnArchiveReleaseURL = URL(
        string: "https://github.com/focus000/VoxFlow/releases/download/v0.1.10/voxflow-models-ncnn-v0.1.10.tar.gz"
    )!
    public nonisolated static let ncnnArchiveExpectedSHA256 = "d5316098472f07e8d9f49cee7dfc4e15e2e06d4182ebf02bddd8f54c7a48b46e"

    public let storageDirectory: URL
    public private(set) var records: [DebugUtteranceRecord] = []
    public var selectedRecordID: UUID?
    public private(set) var playingURL: URL?
    public private(set) var isPasswordShieldActive: Bool = false
    public private(set) var isReevaluatingRecord: Bool = false
    public private(set) var isCoreMLBundleInstalled: Bool = false
    public private(set) var ncnnModelState: NcnnModelInstallState = .notInstalled

    @ObservationIgnored
    private var audioPlayer: AVAudioPlayer?
    @ObservationIgnored
    private let playerRelay = AudioPlayerFinishRelay()
    @ObservationIgnored
    private var lastIssuedTimestampMs: UInt64 = 0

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

    public init(storageDirectory: URL? = nil) {
        self.storageDirectory = storageDirectory ?? Self.defaultStorageDirectory()
        playerRelay.onFinished = { [weak self] in
            Task { @MainActor [weak self] in
                self?.playingURL = nil
                self?.audioPlayer = nil
            }
        }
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
        return record
    }

    /// Marks whether an asynchronous A/B re-evaluation pass is in flight.
    public func setReevaluatingRecord(_ active: Bool) {
        isReevaluatingRecord = active
    }

    /// Appends an A/B model comparison run onto `recordID` (newest first).
    public func appendComparisonRun(_ run: DebugABComparisonRun, toRecordID recordID: UUID) {
        guard let idx = records.firstIndex(where: { $0.id == recordID }) else { return }
        records[idx].comparisonRuns.insert(run, at: 0)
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

    /// Stops playback, deletes all captured `.wav` files in `storageDirectory`, and empties `records`.
    public func clearAll() {
        stop()
        let fm = FileManager.default
        for record in records {
            removeRecordFiles(record)
        }
        if let items = try? fm.contentsOfDirectory(at: storageDirectory, includingPropertiesForKeys: nil) {
            for item in items where item.pathExtension.lowercased() == "wav" {
                if playingURL == item {
                    stop()
                }
                try? fm.removeItem(at: item)
            }
        }
        records.removeAll()
        selectedRecordID = nil
    }

    /// Refreshes local CoreML ANE and `ncnn` comparison model bundle availability badges.
    public func refreshModelAvailability(aneRunner: CoreMLANERunner) {
        isCoreMLBundleInstalled = CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: aneRunner.modelDirectory)
        if ncnnModelState.isDownloading {
            return
        }
        if let resolvedNcnn = aneRunner.ncnnModelsDirectory,
           CoreMLANERunner.hasCompleteNcnnBundle(at: resolvedNcnn) || CoreMLANERunner.hasCompleteNcnnASRBundle(at: resolvedNcnn)
        {
            ncnnModelState = .ready(resolvedNcnn)
        } else {
            ncnnModelState = .notInstalled
        }
    }

    /// Downloads, verifies SHA-256 (`d5316098472f07e8d9f49cee7dfc4e15e2e06d4182ebf02bddd8f54c7a48b46e`), and atomically extracts `voxflow-models-ncnn-v0.1.10.tar.gz` into `~/Library/Application Support/VoxFlow/models`.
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
            return true
        }

        ncnnModelState = .downloading("Downloading voxflow-models-ncnn-v0.1.10.tar.gz…")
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
                return false
            }
            let stagedArchive = tempWork.appendingPathComponent("voxflow-models-ncnn-v0.1.10.tar.gz", isDirectory: false)
            try fm.moveItem(at: downloadedFile, to: stagedArchive)

            ncnnModelState = .downloading("Verifying SHA-256 digest…")
            let actualSHA256 = try Self.computeSHA256Hex(forFileAt: stagedArchive)
            guard actualSHA256.caseInsensitiveCompare(expectedSHA256) == .orderedSame else {
                ncnnModelState = .failed("SHA-256 mismatch")
                return false
            }

            ncnnModelState = .downloading("Extracting ncnn models atomically…")
            let unpackDir = tempWork.appendingPathComponent("unpack", isDirectory: true)
            try fm.createDirectory(at: unpackDir, withIntermediateDirectories: true)

            let unpackOK = try Self.extractTarGz(archiveURL: stagedArchive, into: unpackDir)
            guard unpackOK else {
                ncnnModelState = .failed("tar extraction failed")
                return false
            }

            var resolvedStage = unpackDir
            let nestedModels = unpackDir.appendingPathComponent("models", isDirectory: true)
            if !verifyComplete(resolvedStage), fm.fileExists(atPath: nestedModels.path), verifyComplete(nestedModels) {
                resolvedStage = nestedModels
            }
            guard verifyComplete(resolvedStage) else {
                ncnnModelState = .failed("Incomplete model bundle")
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
            return true
        } catch {
            ncnnModelState = .failed(error.localizedDescription)
            return false
        }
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
