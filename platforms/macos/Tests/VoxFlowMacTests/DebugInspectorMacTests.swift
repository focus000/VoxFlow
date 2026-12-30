import AppKit
@testable import CoreMLANEBridge
import CoreML
import CryptoKit
import Foundation
import RustCoreBridge
import Testing
import VoxFlowFFI
@testable import VoxFlowMac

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
}
