import AppKit
@testable import CoreMLANEBridge
import CoreML
import CryptoKit
import Darwin
import Foundation
import RustCoreBridge
import SwiftUI
import Testing
import VoxFlowFFI
import os
@testable import VoxFlowMac

private final class LoopbackMockMagpieServer: @unchecked Sendable {
    let port: UInt16
    private let listenFD: Int32
    private let lock = NSLock()
    private var closed = false
    private(set) var helloCalls = 0
    private(set) var modelsTranscriptionCalls = 0
    private(set) var modelsChatCalls = 0
    private(set) var audioTranscriptionCalls = 0
    private(set) var qwenAudioChatCalls = 0
    private(set) var chatPolishCalls = 0
    private(set) var sawValidBearerAuth = true

    var baseURL: String {
        "http://127.0.0.1:\(port)/v1"
    }

    init(expectedAPIKey: String = VoxMagpieGatewayConfig.defaultAPIKey) throws {
        let fd = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw NSError(domain: "MockMagpie", code: -1, userInfo: [NSLocalizedDescriptionKey: "socket() failed"])
        }
        var yes: Int32 = 1
        _ = Darwin.setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = in_port_t(0).bigEndian
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))

        let bindRC = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                Darwin.bind(fd, saPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRC == 0, Darwin.listen(fd, 16) == 0 else {
            Darwin.close(fd)
            throw NSError(domain: "MockMagpie", code: -2, userInfo: [NSLocalizedDescriptionKey: "bind/listen failed"])
        }

        var boundAddr = sockaddr_in()
        var boundLen = socklen_t(MemoryLayout<sockaddr_in>.size)
        let nameRC = withUnsafeMutablePointer(to: &boundAddr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                Darwin.getsockname(fd, saPtr, &boundLen)
            }
        }
        guard nameRC == 0 else {
            Darwin.close(fd)
            throw NSError(domain: "MockMagpie", code: -3, userInfo: [NSLocalizedDescriptionKey: "getsockname failed"])
        }

        self.listenFD = fd
        self.port = UInt16(bigEndian: boundAddr.sin_port)

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            self?.acceptLoop(expectedAPIKey: expectedAPIKey)
        }
    }

    deinit {
        stop()
    }

    func stop() {
        lock.lock()
        let alreadyClosed = closed
        closed = true
        lock.unlock()
        if !alreadyClosed {
            _ = Darwin.shutdown(listenFD, SHUT_RDWR)
            _ = Darwin.close(listenFD)
        }
    }

    private func acceptLoop(expectedAPIKey: String) {
        while true {
            var clientAddr = sockaddr_in()
            var clientLen = socklen_t(MemoryLayout<sockaddr_in>.size)
            let clientFD = withUnsafeMutablePointer(to: &clientAddr) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                    Darwin.accept(listenFD, saPtr, &clientLen)
                }
            }
            if clientFD < 0 {
                break
            }
            handleClient(fd: clientFD, expectedAPIKey: expectedAPIKey)
            _ = Darwin.close(clientFD)
        }
    }

    private func handleClient(fd: Int32, expectedAPIKey: String) {
        var tv = timeval(tv_sec: 4, tv_usec: 0)
        _ = Darwin.setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))

        var raw = Data()
        var chunk = [UInt8](repeating: 0, count: 4_096)
        var headerEndOffset: Int?
        var contentLength = 0
        let crlfcrlf = Data([0x0D, 0x0A, 0x0D, 0x0A])

        while true {
            let n = chunk.withUnsafeMutableBytes { buf in
                Darwin.read(fd, buf.baseAddress, buf.count)
            }
            if n <= 0 {
                break
            }
            raw.append(contentsOf: chunk[0..<n])
            if headerEndOffset == nil, let sepRange = raw.range(of: crlfcrlf) {
                headerEndOffset = sepRange.lowerBound
                let headerText = String(decoding: raw[0..<sepRange.lowerBound], as: UTF8.self)
                for line in headerText.split(whereSeparator: \.isNewline) {
                    let parts = line.split(separator: ":", maxSplits: 1)
                    if parts.count == 2,
                       parts[0].trimmingCharacters(in: .whitespaces).lowercased() == "content-length"
                    {
                        contentLength = Int(parts[1].trimmingCharacters(in: .whitespaces)) ?? 0
                    }
                }
            }
            if let sep = headerEndOffset, raw.count >= sep + 4 + contentLength {
                break
            }
        }

        let sep = headerEndOffset ?? raw.count
        let headerString = String(decoding: raw[0..<sep], as: UTF8.self)
        let requestLine = headerString.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
        let bodyData = (sep + 4 <= raw.count) ? Data(raw[(sep + 4)..<raw.count]) : Data()

        let expectedBearer = "authorization: bearer \(expectedAPIKey.lowercased())"
        let hasAuth = headerString.lowercased().contains(expectedBearer)

        let responseBody: String
        lock.lock()
        if !hasAuth {
            sawValidBearerAuth = false
        }
        if requestLine.hasPrefix("GET /api/hello ") {
            helloCalls += 1
            responseBody = #"{"name":"magpie","version":"0.9.4"}"#
        } else if requestLine.hasPrefix("GET /v1/models?kind=transcription ") {
            modelsTranscriptionCalls += 1
            responseBody = #"{"data":[{"id":"openai/gpt-4o-transcribe","owned_by":"openai"}]}"#
        } else if requestLine.hasPrefix("GET /v1/models ") {
            modelsChatCalls += 1
            responseBody = #"{"data":[{"id":"qwen-cn/qwen3-asr-flash","owned_by":"qwen"},{"id":"google/gemini-2.5-flash","owned_by":"google"},{"id":"openai/gpt-4.1-mini","owned_by":"openai"}]}"#
        } else if requestLine.hasPrefix("POST /v1/audio/transcriptions ") {
            let hasRIFF = bodyData.range(of: Data("RIFF".utf8)) != nil
            if hasRIFF {
                audioTranscriptionCalls += 1
            }
            responseBody = #"{"text":"嗯把借口文档推到给特哈布","language":"zh"}"#
        } else if requestLine.hasPrefix("POST /v1/chat/completions ") {
            let bodyStr = String(decoding: bodyData, as: UTF8.self)
            if bodyStr.contains("qwen-cn/qwen3-asr-flash") && bodyStr.contains("data:audio/wav;base64,") {
                qwenAudioChatCalls += 1
                responseBody = #"{"choices":[{"message":{"content":"把接口文档推到 GitHub。"}}]}"#
            } else {
                chatPolishCalls += 1
                responseBody = #"{"choices":[{"message":{"content":"<think>homophone fix</think>把接口文档推到 GitHub。"}}]}"#
            }
        } else {
            responseBody = #"{"error":"not_found"}"#
        }
        lock.unlock()

        let bodyUTF8 = Data(responseBody.utf8)
        let status = hasAuth ? 200 : 401
        let head = "HTTP/1.1 \(status) OK\r\nContent-Type: application/json\r\nContent-Length: \(bodyUTF8.count)\r\nConnection: close\r\n\r\n"
        var fullResp = Data(head.utf8)
        fullResp.append(bodyUTF8)
        fullResp.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            var sent = 0
            while sent < rawBuf.count {
                let n = Darwin.write(fd, base.advanced(by: sent), rawBuf.count - sent)
                if n <= 0 { break }
                sent += n
            }
        }
    }
}

@Suite("macOS v0.1.12 Debug Inspector, Qwen3-4B ANE Multi-Chunk Homophone SLM, 7-ASR / 6-SLM Switcher & Atomic Bundle Downloader Tests")
struct DebugInspectorMacTests {
    private static func resolveRepoModelsRoot() -> URL? {
        var dir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            let candidate = dir.appendingPathComponent("models", isDirectory: true)
            if FileManager.default.fileExists(
                atPath: candidate.appendingPathComponent("sense-voice-int8/model.ncnn.bin").path
            ) {
                return candidate
            }
            let dotGit = dir.appendingPathComponent(".git", isDirectory: false)
            if let gitPointer = try? String(contentsOf: dotGit, encoding: .utf8),
               let prefixRange = gitPointer.range(of: "gitdir:")
            {
                let rawGitDir = gitPointer[prefixRange.upperBound...]
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedGitURL = URL(fileURLWithPath: rawGitDir, relativeTo: dir).standardizedFileURL
                let mainRepoRoot = resolvedGitURL
                    .deletingLastPathComponent()
                    .deletingLastPathComponent()
                    .deletingLastPathComponent()
                let mainModels = mainRepoRoot.appendingPathComponent("models", isDirectory: true)
                if FileManager.default.fileExists(
                    atPath: mainModels.appendingPathComponent("sense-voice-int8/model.ncnn.bin").path
                ) {
                    return mainModels
                }
            }
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path {
                break
            }
            dir = parent
        }
        return nil
    }

    @Test("16 kHz PCM16 WAV atomic write + pure-Swift read roundtrip and bounded 20-entry DebugCaptureStore eviction")
    @MainActor
    func wavRoundtripAndBoundedTwentyEntryEviction() throws {
        let fm = FileManager.default
        let tempDir = fm.temporaryDirectory
            .appendingPathComponent("vf-debug-wav-ring-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: tempDir) }

        let sampleCount = 4_800
        let originalSamples: [Float] = (0..<sampleCount).map { idx in
            let t = Float(idx) / 16_000.0
            return 0.55 * sinf(2.0 * Float.pi * 440.0 * t) + 0.25 * cosf(2.0 * Float.pi * 880.0 * t)
        }
        let roundtripURL = tempDir.appendingPathComponent("roundtrip-16k.wav", isDirectory: false)
        try DebugCaptureStore.writePCM16Mono16kWAV(samples: originalSamples, to: roundtripURL)
        let decodedSamples = try DebugCaptureStore.readPCM16Mono16kWAV(from: roundtripURL)

        #expect(decodedSamples.count == originalSamples.count)
        var maxAbsDiff: Float = 0.0
        for idx in 0..<sampleCount {
            let diff = abs(originalSamples[idx] - decodedSamples[idx])
            if diff > maxAbsDiff {
                maxAbsDiff = diff
            }
        }
        #expect(maxAbsDiff < 0.0001)
        try fm.removeItem(at: roundtripURL)

        let store = DebugCaptureStore(storageDirectory: tempDir)
        let nonSecureCtx = EditorContextSnapshot(
            profile: .proseDocument,
            appName: "Notes",
            appBundleID: "com.apple.Notes",
            isSecureField: false
        )

        var createdRecords: [DebugUtteranceRecord] = []
        for idx in 1...25 {
            let pipelineWave: [Float] = (0..<1_600).map { s in
                0.20 * sinf(Float(s + idx) * 0.15)
            }
            let beanWave: [Float] = (idx % 2 == 0)
                ? (0..<1_600).map { s in 0.35 * cosf(Float(s + idx) * 0.11) }
                : []
            let rec = try #require(
                store.recordUtterance(
                    sessionID: UInt64(idx),
                    source: beanWave.isEmpty ? .localMicrophone : .ankerBeanBLE,
                    context: nonSecureCtx,
                    pipelineSamples16k: pipelineWave,
                    beanRawSamples16k: beanWave,
                    rawTranscript: "raw utterance \(idx)",
                    polishedTranscript: "Polished utterance \(idx).",
                    qwenOutputText: nil,
                    asrModelChoice: .auto,
                    qwenPolishMode: .auto,
                    qwenBackendChoice: .auto,
                    asrBackendUsed: "CoreML ANE · SenseVoiceSmall-INT8",
                    polishEngineUsed: "Tier-1 Deterministic FastPolish",
                    asrLatencyMs: 14.5,
                    polishLatencyMs: 0.4,
                    beanSession: nil,
                    aneRunner: nil
                )
            )
            createdRecords.append(rec)
        }

        #expect(store.records.count == DebugCaptureStore.maxRetainedRecords)
        #expect(store.records.first?.sessionID == 25)
        #expect(store.records.last?.sessionID == 6)

        for evicted in createdRecords.prefix(5) {
            #expect(!fm.fileExists(atPath: evicted.pipelineWavURL.path))
            if let rawBeanURL = evicted.beanRawWavURL {
                #expect(!fm.fileExists(atPath: rawBeanURL.path))
            }
        }
        for retained in createdRecords.suffix(20) {
            #expect(fm.fileExists(atPath: retained.pipelineWavURL.path))
            if let rawBeanURL = retained.beanRawWavURL {
                #expect(fm.fileExists(atPath: rawBeanURL.path))
            }
        }

        store.clearAll()
        #expect(store.records.isEmpty)
        let leftoverWAVs = (try? fm.contentsOfDirectory(at: tempDir, includingPropertiesForKeys: nil))?
            .filter { $0.pathExtension.lowercased() == "wav" } ?? []
        #expect(leftoverWAVs.isEmpty)
    }

    @Test("Password Shield Zero-Logging Invariant: non-secure utterance records pipeline + Anker Bean raw WAVs while isSecureField = true stores ZERO WAVs and ZERO records")
    @MainActor
    func nonSecureBeanRawCaptureVersusStrictPasswordShieldZeroLogging() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-debug-shield-\(UUID().uuidString)", isDirectory: true)
        let captureDir = tempRoot.appendingPathComponent("captures", isDirectory: true)
        let beanDir = tempRoot.appendingPathComponent("bean", isDirectory: true)
        let lexiconURL = tempRoot.appendingPathComponent("lexicon.json", isDirectory: false)
        let suiteName = "com.voxflow.tests.debug-shield.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer {
            try? fm.removeItem(at: tempRoot)
            defaults.removePersistentDomain(forName: suiteName)
        }

        defaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "um send it tomorrow at 3" },
            onFinalizeUtterance: { "um send it tomorrow at 3 wait no 4 pm" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let coordinator = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            enableHardwareBluetooth: false,
            customLexiconURL: lexiconURL,
            customBeanStorageDirectory: beanDir,
            customDebugCaptureDirectory: captureDir,
            userDefaults: defaults,
            environment: ["VOXFLOW_DISABLE_AUTO_MODEL_FETCH": "1"]
        )
        coordinator.axInjector.simulateSelfPIDFrontmost = true
        coordinator.axInjector.simulatedSecureFieldOverride = false
        _ = coordinator.openWelcomeWindow()
        defer { coordinator.closeWelcomeWindow() }

        let beanSession = try #require(coordinator.beanSession)
        let rawBeanSamples: [Float] = (0..<1_600).map { 0.42 * cosf(Float($0) * 0.21) }
        let pipelineSamples: [Float] = (0..<1_600).map { 0.26 * sinf(Float($0) * 0.17) }

        let clockBase = MonotonicMillis.now().rawValue + 1_000
        coordinator.globalTrigger.handlePhysicalTriggerEdge(pressed: true, at: MonotonicMillis(clockBase))
        await coordinator.drainPendingEvents()

        beanSession.seedRawUtterancePCMForTesting(rawBeanSamples)
        #expect(beanSession.rawUtteranceSampleCount == rawBeanSamples.count)
        coordinator.audioEngine.onPCMFrames?(pipelineSamples, 16_000)
        await coordinator.drainPendingEvents()

        coordinator.globalTrigger.handlePhysicalTriggerEdge(pressed: false, at: MonotonicMillis(clockBase + 380))
        await coordinator.drainPendingEvents()

        #expect(coordinator.debugCaptureStore.records.count == 1)
        let firstRecord = try #require(coordinator.debugCaptureStore.records.first)
        #expect(firstRecord.source == .ankerBeanBLE)
        #expect(firstRecord.rawTranscript == "um send it tomorrow at 3 wait no 4 pm")
        #expect(firstRecord.polishedTranscript == "Send it tomorrow at 4:00 PM.")
        #expect(fm.fileExists(atPath: firstRecord.pipelineWavURL.path))
        let beanRawURL = try #require(firstRecord.beanRawWavURL)
        #expect(beanRawURL.lastPathComponent.hasSuffix("-bean-raw.wav"))
        #expect(firstRecord.pipelineWavURL.lastPathComponent.hasSuffix("-pipeline.wav"))
        #expect(fm.fileExists(atPath: beanRawURL.path))

        let decodedBeanRaw = try DebugCaptureStore.readPCM16Mono16kWAV(from: beanRawURL)
        #expect(decodedBeanRaw.count == rawBeanSamples.count)
        #expect(abs(decodedBeanRaw[12] - rawBeanSamples[12]) < 0.001)

        let wavCountBeforeSecure = ((try? fm.contentsOfDirectory(at: captureDir, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.pathExtension.lowercased() == "wav" }
            .count
        #expect(wavCountBeforeSecure == 2)

        beanSession.seedRawUtterancePCMForTesting(rawBeanSamples)
        coordinator.axInjector.simulatedSecureFieldOverride = true

        coordinator.globalTrigger.handlePhysicalTriggerEdge(pressed: true, at: MonotonicMillis(clockBase + 1_000))
        await coordinator.drainPendingEvents()
        #expect(coordinator.debugCaptureStore.isPasswordShieldActive)
        #expect(beanSession.rawUtteranceSampleCount == 0)

        beanSession.seedRawUtterancePCMForTesting(rawBeanSamples)
        #expect(beanSession.rawUtteranceSampleCount == 0)
        coordinator.audioEngine.onPCMFrames?(pipelineSamples, 16_000)
        await coordinator.drainPendingEvents()

        coordinator.globalTrigger.handlePhysicalTriggerEdge(pressed: false, at: MonotonicMillis(clockBase + 1_400))
        await coordinator.drainPendingEvents()

        let wavCountAfterSecure = ((try? fm.contentsOfDirectory(at: captureDir, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.pathExtension.lowercased() == "wav" }
            .count
        #expect(coordinator.debugCaptureStore.records.count == 1)
        #expect(wavCountAfterSecure == wavCountBeforeSecure)
        #expect(beanSession.rawUtteranceSampleCount == 0)

        coordinator.axInjector.simulatedSecureFieldOverride = false
        coordinator.globalTrigger.handlePhysicalTriggerEdge(pressed: true, at: MonotonicMillis(clockBase + 2_000))
        await coordinator.drainPendingEvents()
        #expect(!coordinator.debugCaptureStore.isPasswordShieldActive)

        beanSession.seedRawUtterancePCMForTesting(rawBeanSamples)
        #expect(beanSession.rawUtteranceSampleCount == rawBeanSamples.count)
        coordinator.audioEngine.onPCMFrames?(pipelineSamples, 16_000)
        await coordinator.drainPendingEvents()
        coordinator.globalTrigger.handlePhysicalTriggerEdge(pressed: false, at: MonotonicMillis(clockBase + 2_400))
        await coordinator.drainPendingEvents()

        #expect(coordinator.debugCaptureStore.records.count == 2)
        #expect(coordinator.debugCaptureStore.records.first?.beanRawWavURL != nil)
    }

    @Test("Runtime ASR Model Switcher, Qwen3-0.6B Mode/Backend Switcher, Reset to Auto, and A/B Re-Evaluation on Saved WAVs")
    @MainActor
    func runtimeModelAndQwenSwitchersSyncAndReprocessSavedWAVs() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-debug-switchers-\(UUID().uuidString)", isDirectory: true)
        let suiteName = "com.voxflow.tests.debug-switchers.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer {
            try? fm.removeItem(at: tempRoot)
            defaults.removePersistentDomain(forName: suiteName)
        }

        defaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "um send it tomorrow at 3" },
            onFinalizeUtterance: { "um send it tomorrow at 3 wait no 4 pm" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let coordinator = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            enableHardwareBluetooth: false,
            customLexiconURL: tempRoot.appendingPathComponent("lexicon.json"),
            customBeanStorageDirectory: tempRoot.appendingPathComponent("bean", isDirectory: true),
            customDebugCaptureDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true),
            userDefaults: defaults,
            environment: ["VOXFLOW_DISABLE_AUTO_MODEL_FETCH": "1"]
        )

        #expect(!coordinator.hasActiveDebugOverrides)
        #expect(runner.asrModelOverrideRaw == 0)
        #expect(runner.qwenPolishModeRaw == 0)
        #expect(runner.qwenBackendOverrideRaw == 0)
        #expect(coordinator.sessionQwenPolishMode == .auto)

        for choice in DebugASRModelChoice.allCases where choice != .auto {
            coordinator.debugASRModelChoice = choice
            #expect(runner.asrModelOverrideRaw == choice.rawValue)
            #expect(coordinator.hasActiveDebugOverrides)
        }

        for mode in [DebugQwenPolishMode.offDeterministic, .forceOn, .bypassRaw] {
            coordinator.debugQwenPolishMode = mode
            await coordinator.drainPendingEvents()
            #expect(runner.qwenPolishModeRaw == mode.rawValue)
            #expect(coordinator.sessionQwenPolishMode == mode)
            #expect(coordinator.hasActiveDebugOverrides)
        }

        for backend in DebugQwenBackendChoice.allCases where backend != .auto {
            coordinator.debugQwenBackendChoice = backend
            #expect(runner.qwenBackendOverrideRaw == backend.rawValue)
            #expect(coordinator.hasActiveDebugOverrides)
        }

        coordinator.resetDebugOverridesToAuto()
        await coordinator.drainPendingEvents()
        #expect(!coordinator.hasActiveDebugOverrides)
        #expect(coordinator.debugASRModelChoice == .auto)
        #expect(coordinator.debugQwenPolishMode == .auto)
        #expect(coordinator.debugQwenBackendChoice == .auto)
        #expect(runner.asrModelOverrideRaw == 0)
        #expect(runner.qwenPolishModeRaw == 0)
        #expect(runner.qwenBackendOverrideRaw == 0)
        #expect(coordinator.sessionQwenPolishMode == .auto)

        let silenceFrame = [Float](repeating: 0.0, count: 512)
        let silenceProb = silenceFrame.withUnsafeBufferPointer {
            runner.evaluateVADProbability(pcm: $0, sampleRateHz: 16_000)
        }
        #expect(silenceProb == 0.0)
        #expect(runner.latestVADProbability == 0.0)

        let activeSpeechFrame: [Float] = (0..<512).map { 0.35 * sinf(Float($0) * 0.25) }
        let speechProb = activeSpeechFrame.withUnsafeBufferPointer {
            runner.evaluateVADProbability(pcm: $0, sampleRateHz: 16_000)
        }
        #expect(speechProb > 0.2)
        #expect(runner.latestVADProbability == speechProb)

        for qMode in DebugQwenPolishMode.allCases {
            let preview = VoxCoreSession.previewNcnnPolish(
                modelsDirectory: nil,
                rawText: "um test preview",
                profileTag: VoxContextProfileTag.proseDocument.rawValue,
                qwenMode: qMode
            )
            #expect(preview != nil)
        }

        let beanRawWave: [Float] = (0..<1_600).map { 0.38 * cosf(Float($0) * 0.19) }
        let pipelineWave: [Float] = (0..<1_600).map { 0.24 * sinf(Float($0) * 0.16) }
        let savedRecord = try #require(
            coordinator.debugCaptureStore.recordUtterance(
                sessionID: 42,
                source: .ankerBeanBLE,
                context: EditorContextSnapshot(profile: .chatMessaging, appName: "Slack", appBundleID: "com.tinyspeck.slackmacgap"),
                pipelineSamples16k: pipelineWave,
                beanRawSamples16k: beanRawWave,
                rawTranscript: "um send it tomorrow at 3 wait no 4 pm",
                polishedTranscript: "Send it tomorrow at 4:00 PM.",
                qwenOutputText: nil,
                asrModelChoice: .auto,
                qwenPolishMode: .auto,
                qwenBackendChoice: .auto,
                asrBackendUsed: "CoreML ANE · SenseVoiceSmall-INT8",
                polishEngineUsed: "Tier-1 Deterministic FastPolish",
                asrLatencyMs: 12.0,
                polishLatencyMs: 0.3,
                beanSession: coordinator.beanSession,
                aneRunner: runner
            )
        )

        coordinator.debugASRModelChoice = .ncnnZipformerBilingual
        coordinator.debugQwenPolishMode = .bypassRaw
        let bypassRun = try #require(
            await coordinator.reprocessDebugRecord(savedRecord.id, wavVariant: .ankerBeanRaw)
        )
        #expect(bypassRun.wavVariant == .ankerBeanRaw)
        #expect(bypassRun.asrModel == .ncnnZipformerBilingual)
        #expect(bypassRun.qwenMode == .bypassRaw)
        #expect(bypassRun.rawTranscript == "um send it tomorrow at 3 wait no 4 pm")
        #expect(bypassRun.finalText == "um send it tomorrow at 3 wait no 4 pm")
        #expect(bypassRun.totalLatencyMs >= 0.0 && bypassRun.totalLatencyMs.isFinite)

        coordinator.debugASRModelChoice = .ncnnSenseVoiceInt8
        coordinator.debugQwenPolishMode = .offDeterministic
        let deterministicRun = try #require(
            await coordinator.reprocessDebugRecord(savedRecord.id, wavVariant: .conditionedPipeline)
        )
        #expect(deterministicRun.wavVariant == .conditionedPipeline)
        #expect(deterministicRun.asrModel == .ncnnSenseVoiceInt8)
        #expect(deterministicRun.qwenMode == .offDeterministic)
        #expect(deterministicRun.deterministicText == "Send it tomorrow at 4:00 PM")
        #expect(deterministicRun.finalText == "Send it tomorrow at 4:00 PM")
        #expect(deterministicRun.totalLatencyMs >= 0.0 && deterministicRun.totalLatencyMs.isFinite)

        let updatedRecord = try #require(coordinator.debugCaptureStore.records.first)
        #expect(updatedRecord.comparisonRuns.count == 2)
        #expect(coordinator.sessionStateTag == .idle)
    }

    @Test("Debug Inspector Window Lifecycle: openDebugInspectorWindow / closeDebugInspectorWindow manages activation policy cleanly while preserving VoxCapsulePanel NoFocusSteal")
    @MainActor
    func debugInspectorWindowLifecycleAndNoFocusStealInvariant() {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-debug-win-\(UUID().uuidString)", isDirectory: true)
        let suiteName = "com.voxflow.tests.debug-win.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer {
            try? fm.removeItem(at: tempRoot)
            defaults.removePersistentDomain(forName: suiteName)
        }

        defaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
        let runner = CoreMLANERunner(
            speechOverride: SpeechTranscriberOverride(onPushPCM: { _ in "" }, onFinalizeUtterance: { "" })
        )
        let coordinator = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            enableHardwareBluetooth: false,
            customLexiconURL: tempRoot.appendingPathComponent("lexicon.json"),
            customBeanStorageDirectory: tempRoot.appendingPathComponent("bean", isDirectory: true),
            customDebugCaptureDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true),
            userDefaults: defaults,
            environment: ["VOXFLOW_DISABLE_AUTO_MODEL_FETCH": "1"]
        )

        #expect(VoxFlowCoordinator.openDebugInspectorNotificationName.rawValue == "com.voxflow.macos.openDebugInspector")
        #expect(!coordinator.isDebugInspectorVisible)
        #expect(coordinator.activeCompanionActivationPolicy == .accessory)

        let debugWin = coordinator.openDebugInspectorWindow()
        #expect(debugWin.title == "VoxFlow Debug Inspector \(VoxFlowCoordinator.appVersionDisplayString)")
        #expect(coordinator.isDebugInspectorVisible)
        #expect(coordinator.activeCompanionActivationPolicy == .regular)

        let hudPanel = coordinator.capsuleWindowController.panel
        #expect(!hudPanel.canBecomeKey)
        #expect(!hudPanel.canBecomeMain)
        #expect(hudPanel.styleMask.contains(.nonactivatingPanel))

        _ = coordinator.openWelcomeWindow()
        #expect(coordinator.showWelcomeCard)
        #expect(coordinator.activeCompanionActivationPolicy == .regular)

        coordinator.closeDebugInspectorWindow()
        #expect(!coordinator.isDebugInspectorVisible)
        #expect(coordinator.activeCompanionActivationPolicy == .regular)

        coordinator.closeWelcomeWindow()
        #expect(!coordinator.showWelcomeCard)
        #expect(coordinator.activeCompanionActivationPolicy == .accessory)
        #expect(!hudPanel.canBecomeKey)
        #expect(!hudPanel.canBecomeMain)
    }

    @Test("SHA-256 ncnn Comparison Model Downloader: verifies digest before atomic install and rejects tampered archives")
    @MainActor
    func sha256NcnnComparisonDownloaderVerifiesAndInstallsAtomically() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-ncnn-dl-test-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: tempRoot) }

        let archiveSourceModels = tempRoot
            .appendingPathComponent("src", isDirectory: true)
            .appendingPathComponent("models", isDirectory: true)
        let markerFile = archiveSourceModels
            .appendingPathComponent("sense-voice-int8", isDirectory: true)
            .appendingPathComponent("tokens.txt", isDirectory: false)
        try fm.createDirectory(at: markerFile.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("ncnn-verified-tokens".utf8).write(to: markerFile)

        let tarArchiveURL = tempRoot.appendingPathComponent("voxflow-models-ncnn-v0.1.10.tar.gz", isDirectory: false)
        let tarProc = Process()
        tarProc.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
        tarProc.arguments = ["-czf", tarArchiveURL.path, "-C", tempRoot.appendingPathComponent("src").path, "models"]
        try tarProc.run()
        tarProc.waitUntilExit()
        #expect(tarProc.terminationStatus == 0)

        let archiveBytes = try Data(contentsOf: tarArchiveURL)
        let realSHA256 = SHA256.hash(data: archiveBytes).map { String(format: "%02x", $0) }.joined()

        let emptyCoreMLDir = tempRoot.appendingPathComponent("empty-coreml", isDirectory: true)
        try fm.createDirectory(at: emptyCoreMLDir, withIntermediateDirectories: true)
        let runner = CoreMLANERunner(
            modelDirectory: emptyCoreMLDir,
            ncnnModelsDirectory: tempRoot.appendingPathComponent("uninstalled-ncnn", isDirectory: true),
            environment: [:]
        )
        let store = DebugCaptureStore(storageDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true))

        let badDest = tempRoot.appendingPathComponent("bad-dest", isDirectory: true)
        let badOK = await store.downloadAndInstallNcnnComparisonModels(
            aneRunner: runner,
            archiveURL: tarArchiveURL,
            expectedSHA256: String(repeating: "0", count: 64),
            destinationDirectory: badDest,
            completenessCheck: { dir in
                FileManager.default.fileExists(atPath: dir.appendingPathComponent("sense-voice-int8/tokens.txt").path)
            }
        )
        #expect(!badOK)
        #expect(!fm.fileExists(atPath: badDest.path))
        #expect(store.ncnnModelState == .failed("SHA-256 mismatch"))

        let goodDest = tempRoot.appendingPathComponent("good-dest", isDirectory: true)
        let goodOK = await store.downloadAndInstallNcnnComparisonModels(
            aneRunner: runner,
            archiveURL: tarArchiveURL,
            expectedSHA256: realSHA256,
            destinationDirectory: goodDest,
            completenessCheck: { dir in
                FileManager.default.fileExists(atPath: dir.appendingPathComponent("sense-voice-int8/tokens.txt").path)
            }
        )
        #expect(goodOK)
        #expect(store.ncnnModelState == .ready(goodDest))
        #expect(runner.ncnnModelsDirectory?.standardizedFileURL.path == goodDest.standardizedFileURL.path)
        let installedPayload = try Data(contentsOf: goodDest.appendingPathComponent("sense-voice-int8/tokens.txt"))
        #expect(String(decoding: installedPayload, as: UTF8.self) == "ncnn-verified-tokens")
        #expect(DebugCaptureStore.ncnnArchiveExpectedSHA256 == "d5316098472f07e8d9f49cee7dfc4e15e2e06d4182ebf02bddd8f54c7a48b46e")
    }

    @Test("Real Audio WAV A/B Evaluation: evaluateSamplesForDebug runs CoreML ANE SenseVoiceSmall-INT8 vs ncnn SenseVoiceSmall-INT8 vs ncnn Streaming Zipformer Bilingual without mutating session state")
    func realAudioWavABComparisonAcrossCoreMLAndNcnnModels() throws {
        guard let modelsRoot = Self.resolveRepoModelsRoot() else {
            return
        }
        let obamaWavURL = modelsRoot
            .appendingPathComponent("test-wavs", isDirectory: true)
            .appendingPathComponent("Obama.wav", isDirectory: false)
        guard FileManager.default.fileExists(atPath: obamaWavURL.path) else {
            return
        }

        let fullSamples = try DebugCaptureStore.readPCM16Mono16kWAV(from: obamaWavURL)
        let clipSamples = Array(fullSamples.prefix(160_000))
        #expect(clipSamples.count == 160_000)

        let runner = CoreMLANERunner(ncnnModelsDirectory: modelsRoot)

        let ncnnSenseVoiceEval = runner.evaluateSamplesForDebug(
            samples16k: clipSamples,
            asrModelRaw: DebugASRModelChoice.ncnnSenseVoiceInt8.rawValue,
            qwenModeRaw: DebugQwenPolishMode.offDeterministic.rawValue,
            qwenBackendRaw: DebugQwenBackendChoice.auto.rawValue,
            profileTag: VoxContextProfileTag.proseDocument.rawValue
        )
        #expect(ncnnSenseVoiceEval.rawTranscript.lowercased().contains("thank"))
        #expect(ncnnSenseVoiceEval.finalText.lowercased().contains("thank"))
        #expect(ncnnSenseVoiceEval.asrBackendUsed.contains("ncnn"))
        #expect(ncnnSenseVoiceEval.asrLatencyMs > 0.0)

        if FileManager.default.fileExists(
            atPath: modelsRoot.appendingPathComponent("streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin").path
        ) {
            let ncnnZipformerEval = runner.evaluateSamplesForDebug(
                samples16k: clipSamples,
                asrModelRaw: DebugASRModelChoice.ncnnZipformerBilingual.rawValue,
                qwenModeRaw: DebugQwenPolishMode.bypassRaw.rawValue,
                qwenBackendRaw: DebugQwenBackendChoice.auto.rawValue,
                profileTag: VoxContextProfileTag.proseDocument.rawValue
            )
            #expect(ncnnZipformerEval.rawTranscript.lowercased().contains("thank"))
            #expect(ncnnZipformerEval.finalText == ncnnZipformerEval.rawTranscript)
            #expect(ncnnZipformerEval.asrBackendUsed.contains("Zipformer"))
        }

        if DebugCaptureStore.isOptionalBundleComplete(.qwen3Asr1_7BInt8, inRootDirectory: modelsRoot) {
            let enWavURL = modelsRoot.appendingPathComponent("sense-voice-int8/test_wavs/en.wav", isDirectory: false)
            if FileManager.default.fileExists(atPath: enWavURL.path) {
                let enSamples = try DebugCaptureStore.readPCM16Mono16kWAV(from: enWavURL)
                let qwen17Eval = runner.evaluateSamplesForDebug(
                    samples16k: enSamples,
                    asrModelRaw: DebugASRModelChoice.ncnnQwen3Asr1_7B.rawValue,
                    qwenModeRaw: DebugQwenPolishMode.offDeterministic.rawValue,
                    qwenBackendRaw: DebugQwenBackendChoice.auto.rawValue,
                    profileTag: VoxContextProfileTag.proseDocument.rawValue
                )
                #expect(qwen17Eval.rawTranscript.lowercased().contains("tribal chief"))
                #expect(qwen17Eval.asrBackendUsed.contains("Qwen3-ASR-1.7B"))
            }
        }

        #if arch(arm64)
        if CoreMLANERunner.hostHasNeuralEngineComputeDevice,
           CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: runner.modelDirectory)
        {
            let coremlEval = runner.evaluateSamplesForDebug(
                samples16k: clipSamples,
                asrModelRaw: DebugASRModelChoice.coremlSenseVoiceANE.rawValue,
                qwenModeRaw: DebugQwenPolishMode.offDeterministic.rawValue,
                qwenBackendRaw: DebugQwenBackendChoice.coremlQwenANE.rawValue,
                profileTag: VoxContextProfileTag.proseDocument.rawValue
            )
            #expect(coremlEval.rawTranscript.lowercased().contains("thank"))
            #expect(coremlEval.asrBackendUsed.contains("CoreML ANE"))
            #expect(coremlEval.asrLatencyMs > 0.0)
        }
        #endif
    }

    @Test("v0.1.12 7-ASR (0..=6) & 6-Qwen Backend (0..=5) C99 FFI Tag Mappings, Labels, Clamping, and Qwen Switch Defaulting to ForceOn")
    @MainActor
    func sevenAsrAndSixQwenBackendFFIMappingsAndForceOnSwitchTransition() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-v0112-tags-\(UUID().uuidString)", isDirectory: true)
        let suiteName = "com.voxflow.tests.v0112-tags.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer {
            try? fm.removeItem(at: tempRoot)
            defaults.removePersistentDomain(forName: suiteName)
        }
        defaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")

        #expect(DebugASRModelChoice.allCases.count == 7)
        #expect(DebugASRModelChoice.auto.rawValue == UInt32(VF_ASR_MODEL_AUTO.rawValue))
        #expect(DebugASRModelChoice.coremlSenseVoiceANE.rawValue == UInt32(VF_ASR_MODEL_COREML_SENSE_VOICE_ANE.rawValue))
        #expect(DebugASRModelChoice.ncnnSenseVoiceInt8.rawValue == UInt32(VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8.rawValue))
        #expect(DebugASRModelChoice.ncnnZipformerBilingual.rawValue == UInt32(VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL.rawValue))
        #expect(DebugASRModelChoice.appleOnDeviceSpeech.rawValue == UInt32(VF_ASR_MODEL_APPLE_ON_DEVICE_SPEECH.rawValue))
        #expect(DebugASRModelChoice.ncnnQwen3Asr0_6B.rawValue == UInt32(VF_ASR_MODEL_NCNN_QWEN3_ASR_0_6B_INT8.rawValue))
        #expect(DebugASRModelChoice.ncnnQwen3Asr1_7B.rawValue == UInt32(VF_ASR_MODEL_NCNN_QWEN3_ASR_1_7B_INT8.rawValue))
        #expect(DebugASRModelChoice.ncnnQwen3Asr0_6B.title == "ncnn · Qwen3-ASR-0.6B (Audio-LLM)")
        #expect(DebugASRModelChoice.ncnnQwen3Asr1_7B.title == "ncnn · Qwen3-ASR-1.7B (Audio-LLM)")
        #expect(DebugASRModelChoice.ncnnQwen3Asr0_6B.isQwen3AudioLLM)
        #expect(DebugASRModelChoice.ncnnQwen3Asr1_7B.isQwen3AudioLLM)
        #expect(DebugASRModelChoice.ncnnQwen3Asr0_6B.ncnnBundleSubdirectory == "qwen3-asr-0.6b-int8")
        #expect(DebugASRModelChoice.ncnnQwen3Asr1_7B.ncnnBundleSubdirectory == "qwen3-asr-1.7b-int8")

        #expect(DebugQwenBackendChoice.allCases.count == 6)
        #expect(DebugQwenBackendChoice.auto.rawValue == UInt32(VF_QWEN_BACKEND_AUTO.rawValue))
        #expect(DebugQwenBackendChoice.coremlQwenANE.rawValue == UInt32(VF_QWEN_BACKEND_COREML_ANE.rawValue))
        #expect(DebugQwenBackendChoice.ncnnQwenInt8.rawValue == UInt32(VF_QWEN_BACKEND_NCNN_INT8.rawValue))
        #expect(DebugQwenBackendChoice.coremlQwen3_4B.rawValue == UInt32(VF_QWEN_BACKEND_COREML_QWEN3_4B_ANE.rawValue))
        #expect(DebugQwenBackendChoice.ncnnQwen35_2B.rawValue == UInt32(VF_QWEN_BACKEND_NCNN_QWEN35_2B_INT8.rawValue))
        #expect(DebugQwenBackendChoice.ncnnQwen35_4B.rawValue == UInt32(VF_QWEN_BACKEND_NCNN_QWEN35_4B_INT8.rawValue))
        #expect(DebugQwenBackendChoice.coremlQwen3_4B.title == "CoreML ANE · Qwen3-4B-LUT4 (Homophone Fix)")
        #expect(DebugQwenBackendChoice.ncnnQwen35_2B.title == "ncnn CPU · Qwen3.5-2B-INT8 (Homophone Fix)")
        #expect(DebugQwenBackendChoice.ncnnQwen35_4B.title == "ncnn CPU · Qwen3.5-4B-INT8 (Homophone Fix)")
        #expect(DebugQwenBackendChoice.coremlQwen3_4B.supportsHomophoneCorrection)
        #expect(DebugQwenBackendChoice.ncnnQwen35_2B.supportsHomophoneCorrection)
        #expect(DebugQwenBackendChoice.ncnnQwen35_4B.supportsHomophoneCorrection)
        #expect(!DebugQwenBackendChoice.coremlQwenANE.supportsHomophoneCorrection)
        #expect(!DebugQwenBackendChoice.ncnnQwenInt8.supportsHomophoneCorrection)

        #expect(DebugQwenPolishMode.allCases.map(\.title) == ["Auto", "Force On", "Rule-Only", "Bypass Raw"])

        let runner = CoreMLANERunner(
            speechOverride: SpeechTranscriberOverride(
                onPushPCM: { _ in "um test qwen3 asr" },
                onFinalizeUtterance: { "um test qwen3 asr" }
            )
        )
        runner.asrModelOverrideRaw = 99
        #expect(runner.asrModelOverrideRaw == 0)
        runner.qwenBackendOverrideRaw = 99
        #expect(runner.qwenBackendOverrideRaw == 0)

        let coordinator = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            enableHardwareBluetooth: false,
            customLexiconURL: tempRoot.appendingPathComponent("lexicon.json"),
            customBeanStorageDirectory: tempRoot.appendingPathComponent("bean", isDirectory: true),
            customDebugCaptureDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true),
            userDefaults: defaults,
            environment: ["VOXFLOW_DISABLE_AUTO_MODEL_FETCH": "1"]
        )

        #expect(coordinator.debugQwenPolishMode == .auto)
        #expect(coordinator.isDebugQwenSwitchOn)

        coordinator.isDebugQwenSwitchOn = false
        await coordinator.drainPendingEvents()
        #expect(!coordinator.isDebugQwenSwitchOn)
        #expect(coordinator.debugQwenPolishMode == .offDeterministic)
        #expect(runner.qwenPolishModeRaw == DebugQwenPolishMode.offDeterministic.rawValue)
        #expect(coordinator.sessionQwenPolishMode == .offDeterministic)

        coordinator.isDebugQwenSwitchOn = true
        await coordinator.drainPendingEvents()
        #expect(coordinator.isDebugQwenSwitchOn)
        #expect(coordinator.debugQwenPolishMode == .forceOn)
        #expect(runner.qwenPolishModeRaw == DebugQwenPolishMode.forceOn.rawValue)
        #expect(coordinator.sessionQwenPolishMode == .forceOn)

        coordinator.debugQwenPolishMode = .bypassRaw
        await coordinator.drainPendingEvents()
        #expect(!coordinator.isDebugQwenSwitchOn)
        coordinator.isDebugQwenSwitchOn = true
        await coordinator.drainPendingEvents()
        #expect(coordinator.debugQwenPolishMode == .forceOn)

        for rawTag: UInt32 in 0...6 {
            let asrChoice = try #require(DebugASRModelChoice(rawValue: rawTag))
            coordinator.debugASRModelChoice = asrChoice
            #expect(runner.asrModelOverrideRaw == rawTag)
            let sampleWave: [Float] = (0..<1_600).map { 0.3 * sinf(Float($0) * 0.2) }
            let eval = runner.evaluateSamplesForDebug(
                samples16k: sampleWave,
                asrModelRaw: rawTag,
                qwenModeRaw: DebugQwenPolishMode.offDeterministic.rawValue,
                qwenBackendRaw: DebugQwenBackendChoice.auto.rawValue,
                profileTag: VoxContextProfileTag.proseDocument.rawValue
            )
            #expect(!eval.rawTranscript.isEmpty)
        }

        for rawBackend: UInt32 in 0...5 {
            let backendChoice = try #require(DebugQwenBackendChoice(rawValue: rawBackend))
            coordinator.debugQwenBackendChoice = backendChoice
            #expect(runner.qwenBackendOverrideRaw == rawBackend)
            let preview = VoxCoreSession.previewNcnnPolish(
                modelsDirectory: nil,
                rawText: "um deploy it at 3 wait no 5 pm",
                profileTag: VoxContextProfileTag.proseDocument.rawValue,
                qwenMode: .offDeterministic,
                qwenBackend: backendChoice
            )
            #expect(preview?.text == "Deploy it at 5:00 PM.")
        }
    }

    @Test("QwenANEModelSpec (.qwen3_0_6b & .qwen3_4b) Bundle Validation, Static Completeness Helpers, and Multi-Call Fresh-MLState Determinism + Homophone Correction")
    func qwenAneModelSpecsBundleValidationAndFreshMLStateMultiCallDeterminism() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-qwen-spec-check-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: tempRoot) }

        #expect(QwenANEModelSpec.qwen3_0_6b.subdirectoryName == "qwen3-0.6b-ane")
        #expect(QwenANEModelSpec.qwen3_0_6b.displayName == "CoreML ANE · Qwen3-0.6B-LUT6")
        #expect(QwenANEModelSpec.qwen3_0_6b.contextLength == 512)
        #expect(QwenANEModelSpec.qwen3_0_6b.ffnChunkNames == ["qwen_FFN_PF_lut6_chunk_01of01.mlmodelc"])
        #expect(QwenANEModelSpec.qwen3_0_6b.lmHeadName == "qwen_lm_head_lut6.mlmodelc")
        #expect(!QwenANEModelSpec.qwen3_0_6b.enableHomophoneCorrection)

        #expect(QwenANEModelSpec.qwen3_4b.subdirectoryName == "qwen3-4b-ane")
        #expect(QwenANEModelSpec.qwen3_4b.displayName == "CoreML ANE · Qwen3-4B-LUT4")
        #expect(QwenANEModelSpec.qwen3_4b.contextLength == 1_024)
        #expect(
            QwenANEModelSpec.qwen3_4b.ffnChunkNames == [
                "qwen_FFN_PF_lut4_chunk_01of02.mlmodelc",
                "qwen_FFN_PF_lut4_chunk_02of02.mlmodelc"
            ]
        )
        #expect(QwenANEModelSpec.qwen3_4b.lmHeadName == "qwen_lm_head_lut8.mlmodelc")
        #expect(QwenANEModelSpec.qwen3_4b.enableHomophoneCorrection)

        #expect(!CoreMLQwenANEEngine.hasCompleteBundle(at: tempRoot, spec: .qwen3_0_6b))
        #expect(!CoreMLQwenANEEngine.hasCompleteBundle(at: tempRoot, spec: .qwen3_4b))
        #expect(!CoreMLANERunner.hasCompleteCoreMLQwen4BBundle(at: tempRoot))
        #expect(!CoreMLANERunner.hasCompleteQwen3AsrBundle(at: tempRoot, subdir: "qwen3-asr-0.6b-int8"))
        #expect(!CoreMLANERunner.hasCompleteNcnnSlmBundle(at: tempRoot, subdir: "qwen3.5-2b-int8"))

        for rel in QwenANEModelSpec.qwen3_4b.requiredRelativeFiles {
            let fileURL = tempRoot.appendingPathComponent(rel, isDirectory: false)
            try fm.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data("stub".utf8).write(to: fileURL)
        }
        #expect(CoreMLQwenANEEngine.hasCompleteBundle(at: tempRoot, spec: .qwen3_4b))
        #expect(CoreMLANERunner.hasCompleteCoreMLQwen4BBundle(at: tempRoot))
        #expect(!CoreMLQwenANEEngine.hasCompleteBundle(at: tempRoot, spec: .qwen3_0_6b))

        #if arch(arm64)
        guard #available(macOS 15.0, *),
              CoreMLANERunner.hostHasNeuralEngineComputeDevice,
              let modelsRoot = Self.resolveRepoModelsRoot()
        else {
            return
        }
        let coremlRoot = modelsRoot.appendingPathComponent("coreml-ane", isDirectory: true)

        if CoreMLQwenANEEngine.hasCompleteBundle(at: coremlRoot, spec: .qwen3_0_6b) {
            let engine06B = try CoreMLQwenANEEngine(
                coremlRootDirectory: coremlRoot,
                spec: .qwen3_0_6b,
                computeUnits: .cpuAndNeuralEngine
            )
            let callA1 = try engine06B.rewrite(
                rawText: "呃我们明天下午三点开会，不对改成周四上午十点在305会议室",
                profile: .chatMessaging,
                selectedText: "",
                maxNewTokens: 48,
                budgetMillis: 3_500
            )
            let callInterleavingLong = try engine06B.rewrite(
                rawText: "Translate this paragraph into concise English bullet points",
                profile: .selectedTextCommand,
                selectedText: "这套本地语音输入法在 macOS 上通过苹果神经网络引擎运行多块状态模型，在 Linux 与 Windows 上通过 ncnn 运行量化推理，零云端上传。",
                maxNewTokens: 80,
                budgetMillis: 4_000
            )
            let callA2 = try engine06B.rewrite(
                rawText: "呃我们明天下午三点开会，不对改成周四上午十点在305会议室",
                profile: .chatMessaging,
                selectedText: "",
                maxNewTokens: 48,
                budgetMillis: 3_500
            )
            #expect(!callA1.text.isEmpty)
            #expect(!callInterleavingLong.text.isEmpty)
            #expect(callA1.text == callA2.text)
            #expect(callA1.promptTokens == callA2.promptTokens)
            #expect(callA1.generatedTokens == callA2.generatedTokens)
        }

        if CoreMLQwenANEEngine.hasCompleteBundle(at: coremlRoot, spec: .qwen3_4b) {
            let qwen4BDir = coremlRoot.appendingPathComponent("qwen3-4b-ane", isDirectory: true)
            let inferPlanCfg = MLModelConfiguration()
            inferPlanCfg.computeUnits = .cpuAndNeuralEngine
            inferPlanCfg.functionName = "infer"
            let chunk1Plan = try await CoreMLANERunner.inspectANEComputePlan(
                contentsOf: qwen4BDir.appendingPathComponent("qwen_FFN_PF_lut4_chunk_01of02.mlmodelc", isDirectory: true),
                configuration: inferPlanCfg
            )
            let chunk2Plan = try await CoreMLANERunner.inspectANEComputePlan(
                contentsOf: qwen4BDir.appendingPathComponent("qwen_FFN_PF_lut4_chunk_02of02.mlmodelc", isDirectory: true),
                configuration: inferPlanCfg
            )
            let lmHeadPlan = try await CoreMLANERunner.inspectANEComputePlan(
                contentsOf: qwen4BDir.appendingPathComponent("qwen_lm_head_lut8.mlmodelc", isDirectory: true),
                computeUnits: .cpuAndNeuralEngine
            )
            print("[QWEN3-4B-ANE-PLAN] chunk1_ane=\(chunk1Plan.aneOpCount)/\(chunk1Plan.totalOpCount) chunk2_ane=\(chunk2Plan.aneOpCount)/\(chunk2Plan.totalOpCount) lm_head_ane=\(lmHeadPlan.aneOpCount)/\(lmHeadPlan.totalOpCount)")
            #expect(chunk1Plan.aneOpCount > 0)
            #expect(chunk2Plan.aneOpCount > 0)
            #expect(lmHeadPlan.aneOpCount > 0)

            let loadStartNs = DispatchTime.now().uptimeNanoseconds
            let engine4B = try CoreMLQwenANEEngine(
                coremlRootDirectory: coremlRoot,
                spec: .qwen3_4b,
                computeUnits: .cpuAndNeuralEngine
            )
            let loadMs = Double(DispatchTime.now().uptimeNanoseconds &- loadStartNs) / 1_000_000.0

            let homophoneInput = "嗯帮我看一下这个磨型的笑果和借口文档，然后过一下云端西埃推到给特哈布发个瑞丽斯"
            let homophoneFirst = try engine4B.rewrite(
                rawText: homophoneInput,
                profile: .chatMessaging,
                selectedText: "",
                maxNewTokens: 80,
                budgetMillis: 4_500
            )
            let interleavingCommand = try engine4B.rewrite(
                rawText: "把这句话改得礼貌专业一点但保留今天下班前的截止时间",
                profile: .selectedTextCommand,
                selectedText: "你写的借口文档根本跑不通，今天下班前必须修好。",
                maxNewTokens: 96,
                budgetMillis: 6_000
            )
            let homophoneSecond = try engine4B.rewrite(
                rawText: homophoneInput,
                profile: .chatMessaging,
                selectedText: "",
                maxNewTokens: 80,
                budgetMillis: 4_500
            )
            let unseenQuestion = try engine4B.rewrite(
                rawText: "嗯帮我看下这段戴码的单圆测试过了没有",
                profile: .codeIde,
                selectedText: "",
                maxNewTokens: 64,
                budgetMillis: 4_500
            )
            var warmTrialsMs: [Double] = []
            for _ in 0..<5 {
                let t0 = DispatchTime.now().uptimeNanoseconds
                let trial = try engine4B.rewrite(
                    rawText: homophoneInput,
                    profile: .chatMessaging,
                    selectedText: "",
                    maxNewTokens: 80,
                    budgetMillis: 4_500
                )
                let dtMs = Double(DispatchTime.now().uptimeNanoseconds &- t0) / 1_000_000.0
                #expect(trial.text == homophoneFirst.text)
                warmTrialsMs.append(dtMs)
            }
            let sortedTrials = warmTrialsMs.sorted()
            print("[QWEN3-4B-ANE-HOMOPHONE | load=\(String(format: "%.1f", loadMs))ms N=5 median=\(String(format: "%.1f", sortedTrials[2]))ms range=\(String(format: "%.1f", sortedTrials[0]))..\(String(format: "%.1f", sortedTrials[4]))ms] prompt_tok=\(homophoneFirst.promptTokens) gen_tok=\(homophoneFirst.generatedTokens) prefill=\(String(format: "%.1f", Double(homophoneFirst.prefillMicros)/1000.0))ms decode=\(String(format: "%.1f", Double(homophoneFirst.decodeMicros)/1000.0))ms out='\(homophoneFirst.text)' | unseen='\(unseenQuestion.text)' | cmd='\(interleavingCommand.text)'")

            #expect(!homophoneFirst.text.isEmpty)
            #expect(!interleavingCommand.text.isEmpty)
            #expect(!unseenQuestion.text.isEmpty)
            #expect(homophoneFirst.text == homophoneSecond.text)
            #expect(homophoneFirst.promptTokens > 64)
            #expect(homophoneFirst.text.contains("模型"))
            #expect(homophoneFirst.text.contains("效果"))
            #expect(homophoneFirst.text.contains("接口文档"))
            #expect(homophoneFirst.text.contains("帮我"))
            #expect(!homophoneFirst.text.contains("磨型"))
            #expect(unseenQuestion.text.contains("代码"))
            #expect(unseenQuestion.text.contains("单元测试"))
            #expect(unseenQuestion.text.contains("帮我"))

            let runner = CoreMLANERunner(
                modelDirectory: coremlRoot,
                ncnnModelsDirectory: modelsRoot,
                speechOverride: SpeechTranscriberOverride(
                    onPushPCM: { _ in homophoneInput },
                    onFinalizeUtterance: { homophoneInput }
                )
            )
            let sampleWave: [Float] = (0..<3_200).map { 0.32 * sinf(Float($0) * 0.18) }
            let debugEval4B = runner.evaluateSamplesForDebug(
                samples16k: sampleWave,
                asrModelRaw: DebugASRModelChoice.coremlSenseVoiceANE.rawValue,
                qwenModeRaw: DebugQwenPolishMode.forceOn.rawValue,
                qwenBackendRaw: DebugQwenBackendChoice.coremlQwen3_4B.rawValue,
                profileTag: VoxContextProfileTag.chatMessaging.rawValue
            )
            #expect(debugEval4B.polishEngineUsed == "CoreML ANE · Qwen3-4B-LUT4")
            #expect(debugEval4B.finalText == homophoneFirst.text)
        }
        #endif
    }

    @Test("Per-Bundle On-Demand Atomic Model Downloader: stages file:// fixtures atomically, installs Silero VAD on demand, and leaves zero partial directories on HTML/missing-file failure")
    @MainActor
    func perBundleAtomicModelDownloaderStagesFixturesAndRejectsBrokenMirrors() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-optional-bundle-dl-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: tempRoot) }

        let mirrorRoot = tempRoot.appendingPathComponent("mirror", isDirectory: true)
        let sileroMirrorDir = mirrorRoot.appendingPathComponent("silero-vad", isDirectory: true)
        try fm.createDirectory(at: sileroMirrorDir, withIntermediateDirectories: true)
        try Data("7767517\n1 1\n".utf8).write(to: sileroMirrorDir.appendingPathComponent("silero.ncnn.param"))
        try Data([0x01, 0x02, 0x03, 0x04]).write(to: sileroMirrorDir.appendingPathComponent("silero.ncnn.bin"))

        let qwenAsrMirror = mirrorRoot.appendingPathComponent("qwen3_asr_0.6b_int8", isDirectory: true)
        try fm.createDirectory(at: qwenAsrMirror, withIntermediateDirectories: true)
        for rel in [
            "model.json",
            "vocab.txt",
            "merges.txt",
            "qwen3_asr_mel.ncnn.param",
            "qwen3_asr_mel.ncnn.bin",
            "qwen3_asr_audio_conv.ncnn.param",
            "qwen3_asr_audio_conv.ncnn.bin",
            "qwen3_asr_audio_encoder.ncnn.param",
            "qwen3_asr_audio_encoder.ncnn.bin",
            "qwen3_asr_text_embed.ncnn.param",
            "qwen3_asr_text_embed.ncnn.bin",
            "qwen3_asr_decoder.ncnn.param",
            "qwen3_asr_decoder.ncnn.bin",
            "qwen3_asr_lm_head.ncnn.param"
        ] {
            try Data("fixture-\(rel)".utf8).write(to: qwenAsrMirror.appendingPathComponent(rel))
        }

        let qwen35Mirror = mirrorRoot.appendingPathComponent("qwen3.5_2b_int8", isDirectory: true)
        try fm.createDirectory(at: qwen35Mirror, withIntermediateDirectories: true)
        for rel in [
            "model.json",
            "vocab.txt",
            "merges.txt",
            "qwen3.5_2b_embed_token.ncnn.param",
            "qwen3.5_2b_embed_token.ncnn.bin",
            "qwen3.5_2b_decoder.ncnn.param",
            "qwen3.5_2b_decoder.ncnn.bin",
            "qwen3.5_2b_proj_out.ncnn.param"
        ] {
            try Data("fixture-\(rel)".utf8).write(to: qwen35Mirror.appendingPathComponent(rel))
        }

        let coreml4BMirror = mirrorRoot.appendingPathComponent("anemll_qwen3_4b", isDirectory: true)
        for rel in [
            "meta.yaml",
            "tokenizer_config.json",
            "vocab.json",
            "merges.txt"
        ] {
            let dest = coreml4BMirror.appendingPathComponent(rel)
            try fm.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data("fixture-\(rel)".utf8).write(to: dest)
        }
        for chunk in [
            "qwen_embeddings.mlmodelc",
            "qwen_FFN_PF_lut4_chunk_01of02.mlmodelc",
            "qwen_FFN_PF_lut4_chunk_02of02.mlmodelc",
            "qwen_lm_head_lut8.mlmodelc"
        ] {
            for leaf in [
                "coremldata.bin",
                "metadata.json",
                "model.mil",
                "analytics/coremldata.bin",
                "weights/weight.bin"
            ] {
                let dest = coreml4BMirror.appendingPathComponent("\(chunk)/\(leaf)")
                try fm.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
                try Data("fixture-\(chunk)-\(leaf)".utf8).write(to: dest)
            }
        }

        let targetNcnnRoot = tempRoot.appendingPathComponent("installed-models", isDirectory: true)
        let targetCoreMLRoot = tempRoot.appendingPathComponent("installed-coreml", isDirectory: true)
        let runner = CoreMLANERunner(
            modelDirectory: targetCoreMLRoot,
            ncnnModelsDirectory: targetNcnnRoot,
            environment: [:]
        )
        let store = DebugCaptureStore(
            storageDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true)
        )

        let brokenMirror = mirrorRoot.appendingPathComponent("broken_qwen35_4b", isDirectory: true)
        try fm.createDirectory(at: brokenMirror, withIntermediateDirectories: true)
        try Data("<!DOCTYPE html><html><body>404 Not Found</body></html>".utf8)
            .write(to: brokenMirror.appendingPathComponent("model.json"))

        let failedOK = await store.downloadAndInstallOptionalBundle(
            .ncnnQwen35_4BInt8,
            aneRunner: runner,
            mirrorBaseURLs: [brokenMirror],
            destinationRootDirectory: targetNcnnRoot
        )
        #expect(!failedOK)
        #expect(!fm.fileExists(atPath: targetNcnnRoot.appendingPathComponent("qwen3.5-4b-int8").path))
        #expect(!store.bundleState(for: .ncnnQwen35_4BInt8).isReady)

        let asrOK = await store.downloadAndInstallOptionalBundle(
            .qwen3Asr0_6BInt8,
            aneRunner: runner,
            mirrorBaseURLs: [qwenAsrMirror],
            sileroVadSourceURL: sileroMirrorDir,
            destinationRootDirectory: targetNcnnRoot
        )
        #expect(asrOK)
        #expect(store.bundleState(for: .qwen3Asr0_6BInt8).isReady)
        #expect(CoreMLANERunner.hasCompleteQwen3AsrBundle(at: targetNcnnRoot, subdir: "qwen3-asr-0.6b-int8"))

        let slm2BOK = await store.downloadAndInstallOptionalBundle(
            .ncnnQwen35_2BInt8,
            aneRunner: runner,
            mirrorBaseURLs: [qwen35Mirror],
            destinationRootDirectory: targetNcnnRoot
        )
        #expect(slm2BOK)
        #expect(store.bundleState(for: .ncnnQwen35_2BInt8).isReady)
        #expect(CoreMLANERunner.hasCompleteNcnnSlmBundle(at: targetNcnnRoot, subdir: "qwen3.5-2b-int8"))

        let coreml4BOK = await store.downloadAndInstallOptionalBundle(
            .coremlQwen3_4BAne,
            aneRunner: runner,
            mirrorBaseURLs: [coreml4BMirror],
            destinationRootDirectory: targetCoreMLRoot
        )
        #expect(coreml4BOK)
        #expect(store.bundleState(for: .coremlQwen3_4BAne).isReady)
        #expect(CoreMLANERunner.hasCompleteCoreMLQwen4BBundle(at: targetCoreMLRoot))

        let idempotentRerunOK = await store.downloadAndInstallOptionalBundle(
            .coremlQwen3_4BAne,
            aneRunner: runner,
            mirrorBaseURLs: [brokenMirror],
            destinationRootDirectory: targetCoreMLRoot
        )
        #expect(idempotentRerunOK)

        let leftoverTempItems = ((try? fm.contentsOfDirectory(at: targetNcnnRoot, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.lastPathComponent.hasPrefix(".") }
        #expect(leftoverTempItems.isEmpty)
    }

    @Test("DebugCaptureStore debug_index.json 0600 Atomic Persistence Across Store Reload, v0.1.13 ncnn Fallback Tag, and Base CoreML ANE Manual Retry")
    @MainActor
    func debugIndexJsonAtomicPersistenceReloadAndCoreMLManualRetry() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-debug-index-persist-\(UUID().uuidString)", isDirectory: true)
        let captureDir = tempRoot.appendingPathComponent("captures", isDirectory: true)
        defer { try? fm.removeItem(at: tempRoot) }

        #expect(DebugCaptureStore.ncnnArchiveFallbackTag == "v0.1.13")
        #expect(DebugCaptureStore.ncnnArchiveReleaseURL.absoluteString.contains("v0.1.13"))
        #expect(DebugCaptureStore.ncnnArchiveReleaseURL.lastPathComponent == "voxflow-models-ncnn-v0.1.13.tar.gz")

        let storeA = DebugCaptureStore(storageDirectory: captureDir)
        let sampleWave: [Float] = (0..<1_600).map { 0.28 * sinf(Float($0) * 0.14) }
        let beanWave: [Float] = (0..<1_600).map { 0.34 * cosf(Float($0) * 0.19) }

        let rec1 = try #require(
            storeA.recordUtterance(
                sessionID: 101,
                source: .localMicrophone,
                context: EditorContextSnapshot(
                    profile: .codeIde,
                    appName: "Cursor",
                    appBundleID: "com.todesktop.cursor",
                    windowTitle: "VoxEvalBridge.swift",
                    localeIdentifier: "zh-CN",
                    languageHint: "swift",
                    cursorBefore: "let repo = ",
                    cursorAfter: "\n",
                    isSecureField: false
                ),
                pipelineSamples16k: sampleWave,
                beanRawSamples16k: [],
                rawTranscript: "嗯把借口文档推到给特哈布",
                polishedTranscript: "把借口文档推到 GitHub",
                qwenOutputText: nil,
                asrModelChoice: .coremlSenseVoiceANE,
                qwenPolishMode: .auto,
                qwenBackendChoice: .coremlQwenANE,
                asrBackendUsed: "CoreML ANE · SenseVoiceSmall-INT8",
                polishEngineUsed: "Tier-1 Deterministic FastPolish",
                asrLatencyMs: 14.2,
                polishLatencyMs: 0.4,
                beanSession: nil,
                aneRunner: nil
            )
        )

        let rec2 = try #require(
            storeA.recordUtterance(
                sessionID: 102,
                source: .ankerBeanBLE,
                context: EditorContextSnapshot(
                    profile: .proseDocument,
                    appName: "Notes",
                    appBundleID: "com.apple.Notes",
                    localeIdentifier: "zh-CN",
                    isSecureField: false
                ),
                pipelineSamples16k: sampleWave,
                beanRawSamples16k: beanWave,
                rawTranscript: "今天下午三点发版",
                polishedTranscript: "今天下午3点发版。",
                qwenOutputText: "今天下午3点发版。",
                asrModelChoice: .auto,
                qwenPolishMode: .forceOn,
                qwenBackendChoice: .coremlQwen3_4B,
                asrBackendUsed: "CoreML ANE · SenseVoiceSmall-INT8",
                polishEngineUsed: "CoreML ANE · Qwen3-4B-LUT4",
                asrLatencyMs: 15.1,
                polishLatencyMs: 92.3,
                beanSession: nil,
                aneRunner: nil
            )
        )

        let liveScore = try VoxEvalBridge.scoreText(
            VoxScoreTextRequest(
                hypothesis: rec1.polishedTranscript,
                expectedRef: "把接口文档推到 GitHub",
                rawTranscript: rec1.rawTranscript
            )
        )
        #expect(!liveScore.zeroEdit)
        #expect(liveScore.mer.substitutions == 1)

        storeA.updateGroundTruth(
            forRecordID: rec1.id,
            expectedTranscript: "把接口文档推到 GitHub",
            liveMetrics: liveScore
        )
        storeA.toggleErrorTag(VoxFeedbackErrorTag.homophone.rawValue, forRecordID: rec1.id)
        storeA.toggleErrorTag(VoxFeedbackErrorTag.zhEnCodeSwitch.rawValue, forRecordID: rec1.id)
        storeA.setIncludeAppContext(true, forRecordID: rec1.id)
        storeA.setFeedbackNotes("Homophone 借口 -> 接口", forRecordID: rec1.id)
        storeA.appendComparisonRun(
            DebugABComparisonRun(
                wavVariant: .conditionedPipeline,
                asrModel: .ncnnSenseVoiceInt8,
                qwenMode: .offDeterministic,
                qwenBackend: .auto,
                rawTranscript: "嗯把借口文档推到给特哈布",
                deterministicText: "把借口文档推到 GitHub",
                finalText: "把借口文档推到 GitHub",
                asrBackendUsed: "ncnn · SenseVoiceSmall-INT8",
                polishEngineUsed: "Tier-1 Deterministic FastPolish",
                asrLatencyMs: 42.0,
                polishLatencyMs: 0.3
            ),
            toRecordID: rec1.id
        )
        storeA.selectedRecordID = rec1.id
        storeA.persistIndexAtomically()

        let indexURL = storeA.indexFileURL
        #expect(fm.fileExists(atPath: indexURL.path))
        let attrs = try fm.attributesOfItem(atPath: indexURL.path)
        let posixMode = (attrs[.posixPermissions] as? NSNumber)?.uint16Value ?? 0
        #expect((posixMode & 0o777) == 0o600)

        let reloadedStore = DebugCaptureStore(storageDirectory: captureDir)
        #expect(reloadedStore.records.count == 2)
        #expect(reloadedStore.selectedRecordID == rec1.id)
        let reloadedRec2 = try #require(reloadedStore.records.first(where: { $0.id == rec2.id }))
        #expect(reloadedRec2.hasBeanRawWav)
        #expect(fm.fileExists(atPath: reloadedRec2.pipelineWavURL.path))

        let reloadedRec1 = try #require(reloadedStore.records.first(where: { $0.id == rec1.id }))
        #expect(reloadedRec1.expectedTranscript == "把接口文档推到 GitHub")
        #expect(reloadedRec1.errorTags == ["homophone", "zh_en_code_switch"])
        #expect(reloadedRec1.includeAppContext == true)
        #expect(reloadedRec1.feedbackNotes == "Homophone 借口 -> 接口")
        #expect(reloadedRec1.liveMetrics?.mer.substitutions == 1)
        #expect(reloadedRec1.comparisonRuns.count == 1)
        #expect(reloadedRec1.windowTitle == "VoxEvalBridge.swift")
        #expect(reloadedRec1.languageHint == "swift")

        let emptyCoreMLDir = tempRoot.appendingPathComponent("coreml-target", isDirectory: true)
        let preservedSubdir = emptyCoreMLDir.appendingPathComponent("qwen3-4b-ane", isDirectory: true)
        try fm.createDirectory(at: preservedSubdir, withIntermediateDirectories: true)
        try Data("keep-4b".utf8).write(to: preservedSubdir.appendingPathComponent("meta.yaml"))

        let runner = CoreMLANERunner(
            modelDirectory: emptyCoreMLDir,
            ncnnModelsDirectory: tempRoot.appendingPathComponent("no-ncnn", isDirectory: true),
            environment: [:]
        )
        storeA.refreshModelAvailability(aneRunner: runner)
        #expect(!storeA.isCoreMLBundleInstalled)
        #expect(storeA.coremlModelState == .notInstalled)

        let brokenMirrorDir = tempRoot.appendingPathComponent("broken-coreml-mirror", isDirectory: true)
        try fm.createDirectory(at: brokenMirrorDir, withIntermediateDirectories: true)
        let retryFailed = await storeA.downloadAndInstallBaseCoreMLModels(
            aneRunner: runner,
            mirrorBases: [brokenMirrorDir.absoluteString],
            destinationDirectory: emptyCoreMLDir
        )
        #expect(!retryFailed)
        if case .failed = storeA.coremlModelState {
        } else {
            Issue.record("Expected coremlModelState to report .failed when mirror lacks CoreML files")
        }
        #expect(fm.fileExists(atPath: preservedSubdir.appendingPathComponent("meta.yaml").path))
    }

    @Test("Decoupled Multi-Model Matrix: CoreML ANE (VfEvalHostBridgeVTable) + Real ncnn SenseVoice + Loopback Mock Magpie Gateway -> UtteranceEvalReport + ParetoBenchmarkChart + SVG/HTML Without Mutating Live Dictation Overrides")
    @MainActor
    func decoupledMultiModelMatrixCoreMLNcnnAndMockMagpieWithoutMutatingLiveOverrides() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-eval-matrix-\(UUID().uuidString)", isDirectory: true)
        let suiteName = "com.voxflow.tests.eval-matrix.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        let mockServer = try LoopbackMockMagpieServer(expectedAPIKey: VoxMagpieGatewayConfig.defaultAPIKey)
        defer {
            mockServer.stop()
            try? fm.removeItem(at: tempRoot)
            defaults.removePersistentDomain(forName: suiteName)
        }

        defaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
        let repoModels = Self.resolveRepoModelsRoot()
        let hostAsrCounter = OSAllocatedUnfairLock(initialState: 0)
        let hostSlmCounter = OSAllocatedUnfairLock(initialState: 0)

        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "嗯把借口文档推到给特哈布" },
            onFinalizeUtterance: {
                hostAsrCounter.withLock { $0 += 1 }
                return "嗯把借口文档推到给特哈布"
            },
            onPolishSLM: { _, _, _, _ in
                hostSlmCounter.withLock { $0 += 1 }
                return "把接口文档推到 GitHub。"
            }
        )
        let runner = CoreMLANERunner(
            ncnnModelsDirectory: repoModels,
            speechOverride: override
        )
        let coordinator = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            enableHardwareBluetooth: false,
            customLexiconURL: tempRoot.appendingPathComponent("lexicon.json"),
            customBeanStorageDirectory: tempRoot.appendingPathComponent("bean", isDirectory: true),
            customDebugCaptureDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true),
            userDefaults: defaults,
            environment: ["VOXFLOW_DISABLE_AUTO_MODEL_FETCH": "1"]
        )

        coordinator.debugASRModelChoice = .ncnnZipformerBilingual
        coordinator.debugQwenPolishMode = .bypassRaw
        coordinator.debugQwenBackendChoice = .ncnnQwen35_2B
        await coordinator.drainPendingEvents()

        coordinator.updateMagpieGateway(
            baseURL: mockServer.baseURL,
            apiKey: VoxMagpieGatewayConfig.defaultAPIKey
        )
        let discovery = try #require(await coordinator.discoverMagpieGatewayModels())
        #expect(discovery.gatewayName == "magpie")
        #expect(discovery.gatewayVersion == "0.9.4")
        #expect(discovery.transcriptionModels.map(\.id) == ["openai/gpt-4o-transcribe"])
        #expect(discovery.audioChatModels.map(\.id).contains("qwen-cn/qwen3-asr-flash"))
        #expect(discovery.chatModels.map(\.id).contains("openai/gpt-4.1-mini"))

        let workbenchFile = try #require(coordinator.evalStateDirectory)
            .appendingPathComponent("debug_workbench.json", isDirectory: false)
        #expect(fm.fileExists(atPath: workbenchFile.path))
        let wbPerm = ((try? fm.attributesOfItem(atPath: workbenchFile.path)[.posixPermissions] as? NSNumber)?.uint16Value ?? 0) & 0o777
        #expect(wbPerm == 0o600)

        var selectedAsrs: [VoxEvalAsrTarget] = [
            .local(.coremlSenseVoiceANE),
            .magpie(modelID: "openai/gpt-4o-transcribe"),
            .magpie(modelID: "qwen-cn/qwen3-asr-flash")
        ]
        if let repoModels,
           fm.fileExists(atPath: repoModels.appendingPathComponent("sense-voice-int8/model.ncnn.bin").path)
        {
            selectedAsrs.insert(.local(.ncnnSenseVoiceInt8), at: 1)
        }
        coordinator.evalSelectedAsrTargets = selectedAsrs
        coordinator.evalSelectedPolishTargets = [
            .bypassRaw,
            .deterministicFastPolish,
            .localSlm(.coremlQwenANE),
            .magpieChat(modelID: "openai/gpt-4.1-mini")
        ]
        coordinator.persistEvalWorkbenchConfig()

        var audioSamples: [Float] = (0..<4_800).map { 0.25 * sinf(Float($0) * 0.18) }
        if let repoModels {
            let zhWav = repoModels.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav", isDirectory: false)
            let enWav = repoModels.appendingPathComponent("sense-voice-int8/test_wavs/en.wav", isDirectory: false)
            if fm.fileExists(atPath: zhWav.path), let loaded = try? DebugCaptureStore.readPCM16Mono16kWAV(from: zhWav) {
                audioSamples = Array(loaded.prefix(48_000))
            } else if fm.fileExists(atPath: enWav.path), let loaded = try? DebugCaptureStore.readPCM16Mono16kWAV(from: enWav) {
                audioSamples = Array(loaded.prefix(48_000))
            }
        }

        let captured = try #require(
            coordinator.debugCaptureStore.recordUtterance(
                sessionID: 501,
                source: .ankerBeanBLE,
                context: EditorContextSnapshot(
                    profile: .proseDocument,
                    appName: "Notes",
                    appBundleID: "com.apple.Notes",
                    localeIdentifier: "zh-CN",
                    isSecureField: false
                ),
                pipelineSamples16k: audioSamples,
                beanRawSamples16k: audioSamples,
                rawTranscript: "嗯把借口文档推到给特哈布",
                polishedTranscript: "把借口文档推到 GitHub。",
                qwenOutputText: nil,
                asrModelChoice: .auto,
                qwenPolishMode: .auto,
                qwenBackendChoice: .auto,
                asrBackendUsed: "CoreML ANE · SenseVoiceSmall-INT8",
                polishEngineUsed: "Tier-1 Deterministic FastPolish",
                asrLatencyMs: 12.0,
                polishLatencyMs: 0.4,
                beanSession: nil,
                aneRunner: runner
            )
        )
        coordinator.updateExpectedTranscript(for: captured.id, expectedTranscript: "把接口文档推到 GitHub。")

        let beanRawReport = try #require(
            await coordinator.runMultiModelEvalOnRecord(captured.id, wavVariant: .ankerBeanRaw)
        )
        #expect(beanRawReport.conditionedAudio == true)
        #expect(beanRawReport.cells.count == selectedAsrs.count * 4)

        let hostCallsBeforePipeline = hostAsrCounter.withLock { $0 }
        #expect(hostCallsBeforePipeline == 1)
        #expect(hostSlmCounter.withLock { $0 } == selectedAsrs.count)

        let pipelineReport = try #require(
            await coordinator.runMultiModelEvalOnRecord(captured.id, wavVariant: .conditionedPipeline)
        )
        #expect(pipelineReport.conditionedAudio == false)
        #expect(hostAsrCounter.withLock { $0 } == 2)
        #expect(mockServer.sawValidBearerAuth)
        #expect(mockServer.helloCalls >= 1)
        #expect(mockServer.modelsTranscriptionCalls >= 1)
        #expect(mockServer.modelsChatCalls >= 1)
        #expect(mockServer.audioTranscriptionCalls == 2)
        #expect(mockServer.qwenAudioChatCalls == 2)
        #expect(mockServer.chatPolishCalls == selectedAsrs.count * 2)

        let aneSlmCell = try #require(
            pipelineReport.cells.first {
                $0.asrTarget == .local(.coremlSenseVoiceANE) && $0.polishTarget == .localSlm(.coremlQwenANE)
            }
        )
        #expect(aneSlmCell.polishedTranscript == "把接口文档推到 GitHub。")
        #expect(aneSlmCell.metrics?.zeroEdit == true)
        #expect(aneSlmCell.metrics?.mer.accuracyPct == 100.0)
        #expect(!aneSlmCell.weights.isCloudReference)
        #expect((aneSlmCell.weights.totalWeightBytes ?? 0) > 200_000_000)

        let magpieCell = try #require(
            pipelineReport.cells.first {
                $0.asrTarget == .magpie(modelID: "openai/gpt-4o-transcribe")
                    && $0.polishTarget == .magpieChat(modelID: "openai/gpt-4.1-mini")
            }
        )
        #expect(magpieCell.weights.isCloudReference)
        #expect(magpieCell.weights.totalWeightBytes == nil)
        #expect(magpieCell.metrics?.zeroEdit == true)

        let chart = try #require(coordinator.latestParetoChart)
        #expect(!chart.localPoints.isEmpty)
        #expect(!chart.cloudRefs.isEmpty)
        #expect(!chart.paretoAccuracyIDs.isEmpty)

        let exportDir = tempRoot.appendingPathComponent("exports", isDirectory: true)
        let exported = try coordinator.exportParetoChartArtifacts(
            for: chart,
            outputDirectory: exportDir,
            openHTMLInBrowser: false
        )
        let svgText = try String(contentsOf: exported.svgURL, encoding: .utf8)
        let htmlText = try String(contentsOf: exported.htmlURL, encoding: .utf8)
        #expect(svgText.hasPrefix("<svg "))
        #expect(svgText.contains("Magpie 闭源云端参考轨"))
        #expect(htmlText.contains("<!doctype html>"))
        #expect(htmlText.contains("100% - MER% 上屏准确率"))
        #expect(htmlText.contains("Zero-Edit 整句免改率"))
        #expect(htmlText.contains("100% - Verbatim 逐字准确率"))

        let bypassBeforeRescore = try #require(
            pipelineReport.cells.first {
                $0.asrTarget == .local(.coremlSenseVoiceANE) && $0.polishTarget == .bypassRaw
            }
        )
        #expect(bypassBeforeRescore.metrics?.zeroEdit == false)

        coordinator.updateExpectedTranscript(for: captured.id, expectedTranscript: "把借口文档推到 GitHub。")
        let rescoredRecord = try #require(coordinator.debugCaptureStore.records.first(where: { $0.id == captured.id }))
        #expect(rescoredRecord.liveMetrics?.zeroEdit == true)
        let rescoredAneCell = try #require(
            rescoredRecord.evalMatrixReport?.cells.first {
                $0.asrTarget == .local(.coremlSenseVoiceANE) && $0.polishTarget == .localSlm(.coremlQwenANE)
            }
        )
        #expect(rescoredAneCell.metrics?.zeroEdit == false)
        #expect(rescoredAneCell.metrics?.mer.substitutions == 1)

        coordinator.updateExpectedTranscript(for: captured.id, expectedTranscript: "嗯把借口文档推到给特哈布")
        let secondRescored = try #require(coordinator.debugCaptureStore.records.first(where: { $0.id == captured.id }))
        let rescoredBypassCell = try #require(
            secondRescored.evalMatrixReport?.cells.first {
                $0.asrTarget == .local(.coremlSenseVoiceANE) && $0.polishTarget == .bypassRaw
            }
        )
        #expect(rescoredBypassCell.metrics?.zeroEdit == true)

        #expect(coordinator.debugASRModelChoice == .ncnnZipformerBilingual)
        #expect(coordinator.debugQwenPolishMode == .bypassRaw)
        #expect(coordinator.debugQwenBackendChoice == .ncnnQwen35_2B)
        #expect(runner.asrModelOverrideRaw == DebugASRModelChoice.ncnnZipformerBilingual.rawValue)
        #expect(runner.qwenPolishModeRaw == DebugQwenPolishMode.bypassRaw.rawValue)
        #expect(runner.qwenBackendOverrideRaw == DebugQwenBackendChoice.ncnnQwen35_2B.rawValue)

        let inspectorHosting = NSHostingView(rootView: DebugInspectorView(coordinator: coordinator))
        inspectorHosting.frame = NSRect(x: 0, y: 0, width: 1_040, height: 920)
        inspectorHosting.layoutSubtreeIfNeeded()
        #expect(inspectorHosting.bounds.width == 1_040)
    }

    @Test("Feedback Save to Local Eval Set (Lossless FLAC + Redacted case.json), Saved Eval Set Corpus Run, isSecureField Hard Block, and VOXFLOW_HF_BIN hf upload Roundtrip")
    @MainActor
    func feedbackSaveLosslessFlacRedactionSecureBlockAndMockHfCliUploadRoundtrip() async throws {
        let fm = FileManager.default
        let tempRoot = fm.temporaryDirectory
            .appendingPathComponent("vf-feedback-hf-\(UUID().uuidString)", isDirectory: true)
        let suiteName = "com.voxflow.tests.feedback-hf.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        let priorHfBin = getenv("VOXFLOW_HF_BIN").map { String(cString: $0) }
        defer {
            if let priorHfBin {
                setenv("VOXFLOW_HF_BIN", priorHfBin, 1)
            } else {
                unsetenv("VOXFLOW_HF_BIN")
            }
            try? fm.removeItem(at: tempRoot)
            defaults.removePersistentDomain(forName: suiteName)
        }

        defaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")

        let forbiddenEvalDir = tempRoot.appendingPathComponent("secure-must-not-exist", isDirectory: true)
        var threwSecureError = false
        do {
            _ = try VoxEvalBridge.saveFeedbackCase(
                VoxSaveEvalCaseRequest(
                    evalSetDir: forbiddenEvalDir.path,
                    caseID: "forbidden-secure-case",
                    isSecureField: true,
                    includeAppContext: true,
                    dspPcm16k: [0.1, -0.1, 0.2, -0.2],
                    rawTranscript: "hunter2",
                    polishedOutput: "hunter2",
                    expectedExact: "hunter2"
                )
            )
        } catch let err as VoxCoreFFIError {
            threwSecureError = (err.status == .invalidValue)
        }
        #expect(threwSecureError)
        #expect(!fm.fileExists(atPath: forbiddenEvalDir.path))

        let runner = CoreMLANERunner(
            speechOverride: SpeechTranscriberOverride(
                onPushPCM: { _ in "嗯把借口文档推到给特哈布" },
                onFinalizeUtterance: { "嗯把借口文档推到给特哈布" }
            )
        )
        let coordinator = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            enableHardwareBluetooth: false,
            customLexiconURL: tempRoot.appendingPathComponent("lexicon.json"),
            customBeanStorageDirectory: tempRoot.appendingPathComponent("bean", isDirectory: true),
            customDebugCaptureDirectory: tempRoot.appendingPathComponent("captures", isDirectory: true),
            userDefaults: defaults,
            environment: ["VOXFLOW_DISABLE_AUTO_MODEL_FETCH": "1"]
        )

        let homePath = ProcessInfo.processInfo.environment["HOME"] ?? "/Users/tester"
        let pcmWave: [Float] = (0..<4_000).map { 0.31 * sinf(Float($0) * 0.15) }
        let beanWave: [Float] = (0..<4_000).map { 0.27 * cosf(Float($0) * 0.13) }

        let rec = try #require(
            coordinator.debugCaptureStore.recordUtterance(
                sessionID: 777,
                source: .ankerBeanBLE,
                context: EditorContextSnapshot(
                    profile: .codeIde,
                    appName: "Cursor",
                    appBundleID: "com.todesktop.cursor",
                    windowTitle: "\(homePath)/secret-repo/main.swift",
                    localeIdentifier: "zh-CN",
                    languageHint: "swift",
                    cursorBefore: "Authorization: Bearer sk-proj-1234567890abcdef",
                    cursorAfter: ";",
                    isSecureField: false
                ),
                pipelineSamples16k: pcmWave,
                beanRawSamples16k: beanWave,
                rawTranscript: "嗯把借口文档推到给特哈布",
                polishedTranscript: "把借口文档推到 GitHub。",
                qwenOutputText: nil,
                asrModelChoice: .coremlSenseVoiceANE,
                qwenPolishMode: .auto,
                qwenBackendChoice: .auto,
                asrBackendUsed: "CoreML ANE · SenseVoiceSmall-INT8",
                polishEngineUsed: "Tier-1 Deterministic FastPolish",
                asrLatencyMs: 13.4,
                polishLatencyMs: 0.5,
                beanSession: nil,
                aneRunner: runner
            )
        )

        coordinator.updateExpectedTranscript(for: rec.id, expectedTranscript: "把接口文档推到 GitHub。")
        coordinator.debugCaptureStore.toggleErrorTag(VoxFeedbackErrorTag.homophone.rawValue, forRecordID: rec.id)
        coordinator.debugCaptureStore.toggleErrorTag(VoxFeedbackErrorTag.techTerm.rawValue, forRecordID: rec.id)
        coordinator.debugCaptureStore.setFeedbackNotes(
            "Observed in \(homePath)/notes.md with Bearer sk-secret987654321",
            forRecordID: rec.id
        )
        coordinator.debugCaptureStore.setIncludeAppContext(false, forRecordID: rec.id)

        let savedNoCtx = try #require(
            await coordinator.saveFeedbackCaseForRecord(rec.id, explicitCaseID: "case-no-ctx-777")
        )
        let flacData = try Data(contentsOf: URL(fileURLWithPath: savedNoCtx.dspAudioPath))
        #expect(flacData.starts(with: Data("fLaC".utf8)))
        #expect(savedNoCtx.rawMicAudioPath != nil)
        #expect(savedNoCtx.metadata.appName.isEmpty)
        #expect(savedNoCtx.metadata.windowTitle.isEmpty)
        #expect(savedNoCtx.metadata.cursorBefore.isEmpty)
        #expect(!savedNoCtx.metadata.notes.contains("sk-secret987654321"))
        #expect(savedNoCtx.metadata.notes.contains("[REDACTED_TOKEN]"))
        #expect(!savedNoCtx.metadata.notes.contains(homePath))

        coordinator.debugCaptureStore.setIncludeAppContext(true, forRecordID: rec.id)
        let savedWithCtx = try #require(
            await coordinator.saveFeedbackCaseForRecord(rec.id, explicitCaseID: "case-with-ctx-777")
        )
        #expect(savedWithCtx.metadata.appName == "Cursor")
        #expect(!savedWithCtx.metadata.windowTitle.contains(homePath))
        #expect(savedWithCtx.metadata.cursorBefore.contains("[REDACTED_TOKEN]"))
        #expect(!savedWithCtx.metadata.cursorBefore.contains("sk-proj-1234567890abcdef"))

        let listedCases = try VoxEvalBridge.listSavedFeedbackCases(evalSetDirectory: coordinator.evalSetDirectory)
        #expect(listedCases.count == 2)

        coordinator.evalSelectedAsrTargets = [.local(.coremlSenseVoiceANE)]
        coordinator.evalSelectedPolishTargets = [.deterministicFastPolish]
        let corpusReport = try #require(await coordinator.runMultiModelEvalOnSavedEvalSet())
        #expect(corpusReport.clipCount == 2)
        #expect(corpusReport.pipelines.count == 1)

        let hfLogFile = tempRoot.appendingPathComponent("hf-cli-invocations.log", isDirectory: false)
        let mockHfScript = tempRoot.appendingPathComponent("mock-hf", isDirectory: false)
        let scriptText = """
        #!/bin/sh
        echo "$@" >> "\(hfLogFile.path)"
        if [ "$1" = "auth" ] && [ "$2" = "whoami" ]; then
          echo '{"user":"voxtester"}'
          exit 0
        fi
        if [ "$1" = "upload" ]; then
          STAGE_DIR="$3"
          if [ ! -f "$STAGE_DIR/case.json" ] || [ ! -f "$STAGE_DIR/metadata.jsonl" ] || [ ! -f "$STAGE_DIR/dsp_in_16k.flac" ]; then
            echo "missing staged case artifacts" >&2
            exit 2
          fi
          exit 0
        fi
        exit 1
        """
        try Data(scriptText.utf8).write(to: mockHfScript)
        _ = Darwin.chmod(mockHfScript.path, mode_t(0o755))
        setenv("VOXFLOW_HF_BIN", mockHfScript.path, 1)

        let uploadReceipt = try #require(
            await coordinator.uploadFeedbackCaseToHuggingFaceForRecord(rec.id)
        )
        #expect(uploadReceipt.repoID == "voxtester/voxflow-eval-vault")
        #expect(uploadReceipt.datasetURL == "https://huggingface.co/datasets/voxtester/voxflow-eval-vault")
        #expect(uploadReceipt.remotePath == "cases/case-with-ctx-777")

        let cliLog = try String(contentsOf: hfLogFile, encoding: .utf8)
        #expect(cliLog.contains("auth whoami"))
        #expect(cliLog.contains("upload voxtester/voxflow-eval-vault"))
        #expect(cliLog.contains("--type dataset --private"))

        let persistedReload = DebugCaptureStore(storageDirectory: coordinator.debugCaptureStore.storageDirectory)
        let persistedRec = try #require(persistedReload.records.first(where: { $0.id == rec.id }))
        #expect(persistedRec.savedCaseDir == savedWithCtx.caseDir)
        #expect(persistedRec.hfDatasetUrl == "https://huggingface.co/datasets/voxtester/voxflow-eval-vault")

        coordinator.debugCaptureStore.applySecureFieldShield(
            isSecureField: true,
            beanSession: coordinator.beanSession,
            aneRunner: runner
        )
        #expect(coordinator.isFeedbackBlockedBySecureShield(for: rec))
        let blockedSave = await coordinator.saveFeedbackCaseForRecord(rec.id, explicitCaseID: "must-not-save-under-shield")
        #expect(blockedSave == nil)
        let blockedUpload = await coordinator.uploadFeedbackCaseToHuggingFaceForRecord(rec.id)
        #expect(blockedUpload == nil)
        #expect(
            !fm.fileExists(
                atPath: coordinator.evalSetDirectory
                    .appendingPathComponent("user_cases/must-not-save-under-shield")
                    .path
            )
        )
    }
}
