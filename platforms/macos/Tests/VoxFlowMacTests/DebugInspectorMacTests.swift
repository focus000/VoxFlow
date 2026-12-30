import AppKit
@testable import CoreMLANEBridge
import CryptoKit
import Foundation
import RustCoreBridge
import Testing
@testable import VoxFlowMac

@Suite("macOS v0.1.11 Debug Inspector, Runtime Model Switcher, Bean Raw WAV & Password Shield Tests")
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

        for backend in [DebugQwenBackendChoice.coremlQwenANE, .ncnnQwenInt8] {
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
}
