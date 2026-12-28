import AppKit
@preconcurrency import Carbon.HIToolbox
import CoreML
import CoreMLANEBridge
import Foundation
import RustCoreBridge
import Testing
import os
@testable import VoxFlowMac

@Suite("CoreML ANE 7-Rule Bridge Tests")
struct CoreMLANEBridgeTests {
    @Test("Rule 1 & Rule 7: Apple Silicon selects .cpuAndNeuralEngine, Intel selects .all, and A16 triggers #828 FP16/LUT6 guard")
    func hardwareProfileComputeUnitsAndA16Guard() {
        let m4Chip = ANEHardwareProfile.classifyChip(
            isArm64: true,
            brand: "Apple M4 Pro",
            modelIdentifier: "Mac16,7"
        )
        let m4Profile = ANEHardwareProfile(
            chipGeneration: m4Chip,
            tier: .s1AppleSiliconMac,
            machineIdentifier: "Mac16,7",
            cpuBrandString: "Apple M4 Pro",
            physicalPerformanceCores: 10,
            logicalCores: 14,
            totalMemoryBytes: 24 * 1024 * 1024 * 1024
        )
        #expect(m4Profile.chipGeneration == .m4)
        #expect(m4Profile.mlComputeUnits == .cpuAndNeuralEngine)
        #expect(!m4Profile.requiresA16FP16EncoderGuard)
        #expect(m4Profile.asrEncoderQuantization == .int8OrSparsePalette)
        #expect(m4Profile.supportsTier3SpeculativeSLM)

        let intelChip = ANEHardwareProfile.classifyChip(
            isArm64: false,
            brand: "Intel(R) Core(TM) i9-9980HK",
            modelIdentifier: "MacBookPro16,1"
        )
        let intelProfile = ANEHardwareProfile(
            chipGeneration: intelChip,
            tier: .intelFallback,
            machineIdentifier: "MacBookPro16,1",
            cpuBrandString: "Intel(R) Core(TM) i9-9980HK",
            physicalPerformanceCores: 8,
            logicalCores: 16,
            totalMemoryBytes: 16 * 1024 * 1024 * 1024
        )
        #expect(intelProfile.mlComputeUnits == .all)
        #expect(!intelProfile.supportsTier3SpeculativeSLM)

        for modelID in ["iPhone15,2", "iPhone15,3", "iPhone16,1", "iPhone16,2"] {
            let chip = ANEHardwareProfile.classifyChip(
                isArm64: true,
                brand: "Apple A16 Bionic",
                modelIdentifier: modelID
            )
            let a16Profile = ANEHardwareProfile(
                chipGeneration: chip,
                tier: .s2AppleSiliconMobile,
                machineIdentifier: modelID,
                cpuBrandString: "Apple A16 Bionic",
                physicalPerformanceCores: 2,
                logicalCores: 6,
                totalMemoryBytes: 6 * 1024 * 1024 * 1024
            )
            #expect(a16Profile.requiresA16FP16EncoderGuard)
            #expect(a16Profile.asrEncoderQuantization == .lut6OrFP16SafeForA16)
            #expect(a16Profile.mlComputeUnits == .cpuAndNeuralEngine)
        }
    }

    @Test("Rule 2 & Rule 4: BC1S 4D tensor layout aligns last axis to 64 bytes (32 FP16) and routes static buckets")
    func bc1sAlignmentAndStaticBuckets() throws {
        let shape = BC1SShape(channels: 48, logicalSequence: 37)
        #expect(shape.dimensions == [1, 48, 1, 64])
        #expect(shape.rowStrideBytes == 128)
        #expect(shape.is64ByteAligned)

        #expect(PolishTokenBucket.select(forTokenCount: 18) == .tokens64)
        #expect(PolishTokenBucket.select(forTokenCount: 65) == .tokens128)
        #expect(PolishTokenBucket.select(forTokenCount: 210) == .tokens256)
        #expect(StreamingASRChunkBucket.select(forSampleCount: 2_560) == .ms160)
        #expect(StreamingASRChunkBucket.select(forSampleCount: 4_000) == .ms320)
        #expect(FinalASRWindowBucket.select(forSampleCount: 64_000) == .seconds5)
        #expect(FinalASRWindowBucket.select(forSampleCount: 120_000) == .seconds15)

        let pingPong = try IOSurfacePingPongBuffer(shape: shape)
        let slotA = pingPong.nextSlot()
        let slotB = pingPong.nextSlot()
        #expect(slotA !== slotB)
        try slotA.writeChannelMajorFP16(activeSequence: 37) { channel, seq in
            Float(channel * 100 + seq)
        }
    }

    @Test("Rule 3 & Rule 5: Prompt-Lookup Speculative Decoding (PLD K=8) and In-Model Chunked Argmax")
    func pldSpeculativeVerificationAndChunkedArgmax() {
        let source: [Int32] = [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21]
        let pld = PromptLookupDraftEngine(sourceTokens: source, draftK: 8)
        let draft = pld.proposeDraft(forGeneratedPrefix: [99, 10, 11, 12])
        #expect(draft == [13, 14, 15, 16, 17, 18, 19, 20])

        let verified = PromptLookupDraftEngine.verifyDraftBatch(
            draftTokens: [13, 14, 15, 16],
            targetPredictions: [13, 14, 42, 16, 17],
            eosToken: 999
        )
        #expect(verified.acceptedTokens == [13, 14, 42])
        #expect(!verified.hitEOS)

        let candidates = [
            ArgmaxChunkCandidate(chunkIndex: 0, localArgmax: 12, maxLogit: 4.2),
            ArgmaxChunkCandidate(chunkIndex: 12, localArgmax: 3_451, maxLogit: 19.75),
            ArgmaxChunkCandidate(chunkIndex: 15, localArgmax: 100, maxLogit: 19.75)
        ]
        let winner = InModelArgmaxReducer.selectGlobalWinner(
            chunks: candidates,
            chunkVocabularySpan: 9_496,
            totalVocabularySize: 151_936
        )
        #expect(winner.tokenID == Int32(12 * 9_496 + 3_451))
    }
}

@Suite("macOS Non-Activating HUD & Context Classifier Tests")
@MainActor
struct VoxFlowMacUITests {
    @Test("INVARIANT NoFocusSteal: VoxCapsulePanel never becomes key or main window")
    func capsulePanelNeverTakesFocus() {
        let panel = VoxCapsulePanel(contentRect: NSRect(x: 0, y: 0, width: 176, height: 40))
        #expect(!panel.canBecomeKey)
        #expect(!panel.canBecomeMain)
        #expect(panel.styleMask.contains(.nonactivatingPanel))
        #expect(panel.styleMask.contains(.borderless))
        #expect(panel.level == .statusBar)
        #expect(panel.collectionBehavior.contains(.canJoinAllSpaces))
        #expect(panel.collectionBehavior.contains(.fullScreenAuxiliary))
    }

    @Test("break-ui #4, #7, #8: Whispered speech bar visibility and Unicode grapheme tail slicing")
    func perceptualWaveformAndGraphemeSafety() {
        let whisperBar = AppleDesignTokens.perceptualBarHeight(barEnergy: 0.01, rmsDBFS: -42.0)
        #expect(whisperBar >= 0.08)

        let clippedBar = AppleDesignTokens.perceptualBarHeight(barEnergy: 4.5, rmsDBFS: 3.0)
        #expect(clippedBar == 1.0)

        var cSnap = HudCapsuleSnapshot.idle
        let complex = "Đặng Thị Hồng Nhung 说：请检查 🚀 CoreML ANE 的 UTF-16 grapheme clusters!"
        cSnap = HudCapsuleSnapshot(
            visible: true,
            canTakeFocus: false,
            secureLock: false,
            ghostHasTopFade: true,
            state: .capturing,
            triggerMode: .pushToTalk,
            geometry: .ghost380x88,
            signal: .recordingVermilion,
            contextBadge: .codeIde,
            widthPt: 380,
            heightPt: 88,
            cornerRadiusPt: 20,
            ghostVisualLines: 2,
            sessionID: VoxSessionID(1),
            elapsed: MonotonicMillis(1_200),
            rmsDBFS: DecibelsFS(-24.0),
            bars: Array(repeating: 0.4, count: 9),
            elapsedLabel: "0:01",
            badgeLabel: "Code",
            ghostText: complex
        )
        let tail = cSnap.tailPinnedGhostText(maxGraphemes: 24)
        #expect(tail.count == 24)
        #expect(!cSnap.canTakeFocus)
    }

    @Test("Active-app context classifier distinguishes IDE, Terminal, Chat, Email, and Selected-Text Rewrite")
    func contextProfileClassification() {
        let cursorIDE = AXContextInjector.classifyProfile(
            bundleID: "com.todesktop.230313mzl4w4u92",
            windowTitle: "CoreMLANERunner.swift",
            selectedText: nil
        )
        #expect(cursorIDE.profile == .codeIde)
        #expect(cursorIDE.languageHint == "swift")

        let ghostty = AXContextInjector.classifyProfile(
            bundleID: "com.mitchellh.ghostty",
            windowTitle: "zsh",
            selectedText: nil
        )
        #expect(ghostty.profile == .terminalCli)

        let rewrite = AXContextInjector.classifyProfile(
            bundleID: "com.apple.mail",
            windowTitle: "Draft",
            selectedText: "Please review this paragraph."
        )
        #expect(rewrite.profile == .selectedTextCommand)
    }

    @Test("AppKit Welcome NSWindow opens reliably on launch or Launchpad click and closes cleanly")
    func welcomeWindowOpensAndClosesReliably() {
        #expect(VoxFlowCoordinator.openWelcomeNotificationName.rawValue == "com.voxflow.macos.openWelcome")
        let coord = VoxFlowCoordinator()
        let win = coord.openWelcomeWindow()
        #expect(win.title == "Welcome to VoxFlow")
        #expect(coord.showWelcomeCard)
        coord.closeWelcomeWindow()
        #expect(!coord.showWelcomeCard)
    }
}

private final class ReentrantCallbackProbe: VoxClientCallbackSink, @unchecked Sendable {
    private let lock = NSLock()
    private weak var session: VoxCoreSession?
    private var reentrantReads: Int = 0
    private var committed: [String] = []

    func attach(session: VoxCoreSession) {
        lock.lock()
        self.session = session
        lock.unlock()
    }

    var reentrantReadCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return reentrantReads
    }

    var committedTexts: [String] {
        lock.lock()
        defer { lock.unlock() }
        return committed
    }

    private func probeSessionReentrantly() {
        lock.lock()
        let currentSession = session
        lock.unlock()
        guard let currentSession else { return }
        _ = currentSession.isMicActive
        _ = currentSession.stateTag
        _ = currentSession.currentSessionID
        _ = currentSession.historyCount
        lock.lock()
        reentrantReads += 1
        lock.unlock()
    }

    func onSetPreedit(_ preeditText: String) -> Bool {
        _ = preeditText
        probeSessionReentrantly()
        return true
    }

    func onClearPreedit() -> Bool {
        probeSessionReentrantly()
        return true
    }

    func onCommitText(_ committedText: String, replaceSelection: Bool) -> Bool {
        _ = replaceSelection
        probeSessionReentrantly()
        lock.lock()
        committed.append(committedText)
        lock.unlock()
        return true
    }

    func onReplaceLastCommit(oldText: String, newText: String) -> Bool {
        _ = oldText
        _ = newText
        probeSessionReentrantly()
        return true
    }

    func onHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        _ = snapshot
        probeSessionReentrantly()
    }

    func onClipboardFallback(_ text: String) -> Bool {
        _ = text
        probeSessionReentrantly()
        return true
    }
}

@Suite("macOS Deadlock Elimination & Multi-Threaded Stress Tests")
struct VoxFlowDeadlockRegressionTests {
    @Test("Root Cause 1: Same-thread re-entrant VoxCoreSession reads inside synchronous FFI callbacks never self-deadlock")
    func reentrantVoxCoreSessionCallbacksNeverDeadlock() throws {
        let probe = ReentrantCallbackProbe()
        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "um send it tomorrow at 3" },
            onFinalizeUtterance: { "um send it tomorrow at 3 wait no 4 pm" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        probe.attach(session: session)

        let speechPCM: [Float] = (0..<1_600).map { idx in
            0.30 * sinf(Float(idx) * 0.18)
        }
        let ctx = AXContextInjector.makeInProcessSelfContextSnapshot()

        try session.triggerDown(at: MonotonicMillis(1_000), context: ctx)
        try speechPCM.withUnsafeBufferPointer { buf in
            try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(1_100))
        }
        try session.triggerUp(at: MonotonicMillis(1_450))

        #expect(probe.reentrantReadCount >= 4)
        #expect(probe.committedTexts == ["Send it tomorrow at 4:00 PM."])
        #expect(session.stateTag == .committedWatch)
        #expect(!session.isMicActive)
    }

    @Test("Root Causes 1-4: 200-iteration multi-threaded VoxFlowCoordinator + CoreAudio flood + self-PID AX stress completes in < 2.0s and commits polished speech into welcomeSandboxText")
    @MainActor
    func coordinatorMultithreadedStressAndWelcomeSandboxCommit() async throws {
        let tempLexiconURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("voxflow_stress_lexicon_\(UUID().uuidString).json")
        defer {
            try? FileManager.default.removeItem(at: tempLexiconURL)
            UserDefaults.standard.removeObject(forKey: "com.voxflow.macos.welcomeCompleted")
        }

        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "um send it tomorrow at 3" },
            onFinalizeUtterance: { "um send it tomorrow at 3 wait no 4 pm" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let coord = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            customLexiconURL: tempLexiconURL
        )
        coord.axInjector.simulateSelfPIDFrontmost = true
        _ = coord.openWelcomeWindow()

        #expect(AXContextInjector.isCurrentProcess(pid: ProcessInfo.processInfo.processIdentifier))
        let selfSnapStart = DispatchTime.now().uptimeNanoseconds
        let selfCtx = coord.axInjector.snapshotFocusedAppContext()
        let selfSnapMs = Double(DispatchTime.now().uptimeNanoseconds &- selfSnapStart) / 1_000_000.0
        #expect(selfCtx.appName == "VoxFlow")
        #expect(selfCtx.profile == .proseDocument)
        #expect(selfSnapMs < 15.0)

        let speechPCM: [Float] = (0..<1_600).map { idx in
            0.30 * sinf(Float(idx) * 0.18)
        }
        let onPCM = coord.audioEngine.onPCMFrames
        let maxInFlightBox = OSAllocatedUnfairLock(initialState: 0)

        let wallStartNanos = DispatchTime.now().uptimeNanoseconds

        let audioGroup = Self.startBackgroundAudioFlood(
            onPCM: onPCM,
            speechPCM: speechPCM,
            coord: coord,
            maxInFlightBox: maxInFlightBox
        )

        var syntheticClock = MonotonicMillis.now().rawValue + 1_000
        for iter in 0..<200 {
            let downAt = MonotonicMillis(syntheticClock)
            coord.globalTrigger.handlePhysicalTriggerEdge(pressed: true, at: downAt)

            let snap = coord.axInjector.snapshotFocusedAppContext()
            #expect(snap.appName == "VoxFlow")
            #expect(coord.axInjector.readFocusedValueSlice() == nil)
            _ = coord.axInjector.tryCommitViaAccessibility("probe")

            if iter % 11 == 0 {
                let quickUp = MonotonicMillis(syntheticClock + 80)
                coord.globalTrigger.handlePhysicalTriggerEdge(pressed: false, at: quickUp)
                let secondDown = MonotonicMillis(syntheticClock + 180)
                coord.globalTrigger.handlePhysicalTriggerEdge(pressed: true, at: secondDown)
                let secondUp = MonotonicMillis(syntheticClock + 260)
                coord.globalTrigger.handlePhysicalTriggerEdge(pressed: false, at: secondUp)
                _ = coord.handleEscapeKey(at: MonotonicMillis(syntheticClock + 300))
                syntheticClock += 500
            } else {
                let upAt = MonotonicMillis(syntheticClock + 360)
                coord.globalTrigger.handlePhysicalTriggerEdge(pressed: false, at: upAt)
                if iter % 5 == 0 {
                    coord.toggleHandsFreeFromMenu()
                    _ = coord.handleEscapeKey(at: MonotonicMillis(syntheticClock + 420))
                }
                if iter % 7 == 0 {
                    coord.observePostCommitSurroundingEdit(
                        "Send VoxFlow tomorrow at 4:00 PM.",
                        at: MonotonicMillis(syntheticClock + 460)
                    )
                }
                syntheticClock += 600
            }

            if iter % 16 == 15 {
                await Task.yield()
            }
        }

        await Self.awaitDispatchGroup(audioGroup)
        _ = coord.handleEscapeKey(at: MonotonicMillis(syntheticClock + 100))
        await coord.drainPendingEvents()

        coord.welcomeSandboxText = ""
        coord.showWelcomeCard = true

        let finalStart = MonotonicMillis(syntheticClock + 1_000)
        coord.globalTrigger.handlePhysicalTriggerEdge(pressed: true, at: finalStart)
        await coord.drainPendingEvents()
        #expect(coord.hudSnapshot.state == .capturing)
        #expect(coord.audioEngine.isCapturing)

        onPCM?(speechPCM, 16_000)
        await coord.drainPendingEvents()

        coord.globalTrigger.handlePhysicalTriggerEdge(
            pressed: false,
            at: MonotonicMillis(finalStart.rawValue + 380)
        )
        await coord.drainPendingEvents()

        let elapsedSeconds = Double(DispatchTime.now().uptimeNanoseconds &- wallStartNanos) / 1_000_000_000.0
        let maxInFlight = maxInFlightBox.withLock { $0 }

        #expect(elapsedSeconds < 2.0)
        #expect(maxInFlight <= 8)
        #expect(!coord.audioEngine.isCapturing)
        #expect(coord.sessionStateTag == .committedWatch)
        #expect(coord.welcomeSandboxText == "Send it tomorrow at 4:00 PM.")

        #expect(coord.handleUndoShortcut(at: MonotonicMillis(finalStart.rawValue + 700)))
        await coord.drainPendingEvents()
        #expect(coord.welcomeSandboxText == "um send it tomorrow at 3 wait no 4 pm")

        #expect(coord.handleUndoShortcut(at: MonotonicMillis(finalStart.rawValue + 1_000)))
        await coord.drainPendingEvents()
        #expect(coord.welcomeSandboxText.isEmpty)
        #expect(coord.sessionStateTag == .idle)

        coord.closeWelcomeWindow()
    }

    private static func startBackgroundAudioFlood(
        onPCM: (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void)?,
        speechPCM: [Float],
        coord: VoxFlowCoordinator,
        maxInFlightBox: OSAllocatedUnfairLock<Int>
    ) -> DispatchGroup {
        let group = DispatchGroup()
        for _ in 0..<4 {
            group.enter()
            DispatchQueue.global(qos: .userInteractive).async {
                for _ in 0..<200 {
                    onPCM?(speechPCM, 16_000)
                    let observed = coord.inFlightPCMChunkCount
                    maxInFlightBox.withLock { currentMax in
                        if observed > currentMax {
                            currentMax = observed
                        }
                    }
                }
                group.leave()
            }
        }
        return group
    }

    private static func awaitDispatchGroup(_ group: DispatchGroup) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            group.notify(queue: DispatchQueue.global(qos: .userInteractive)) {
                continuation.resume()
            }
        }
    }
}

@Suite("macOS Trigger Shortcut (.fnHold 250ms Conflict-Free & .f5 Instant Trigger) Tests")
@MainActor
struct MacTriggerShortcutTests {
    @Test(".fnHold: single-tap Fn, double-tap Fn, and Fn+Key / Fn+Modifier chords produce 0 trigger events; holding Fn >=260ms and releasing at 280ms/320ms runs PushToTalk and seals on release")
    func fnHoldEliminatesInputMethodConflictAndNeverLatchesToggle() throws {
        let trigger = GlobalFnTrigger(shortcut: .fnHold)
        var downTimestamps: [UInt64] = []
        var upTimestamps: [UInt64] = []
        var doubleTapTimestamps: [UInt64] = []

        trigger.onTriggerDown = { downTimestamps.append($0.rawValue) }
        trigger.onTriggerUp = { upTimestamps.append($0.rawValue) }
        trigger.onDoubleTap = { doubleTapTimestamps.append($0.rawValue) }

        let fnCode = UInt16(kVK_Function)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(1_000))
        #expect(!trigger.advancePendingHoldTimerIfDue(at: MonotonicMillis(1_080)))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(1_080))
        #expect(downTimestamps.isEmpty)
        #expect(upTimestamps.isEmpty)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(2_000))
        #expect(!trigger.advancePendingHoldTimerIfDue(at: MonotonicMillis(2_180)))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(2_180))
        #expect(downTimestamps.isEmpty)
        #expect(upTimestamps.isEmpty)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(3_000))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(3_080))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(3_150))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(3_230))
        #expect(downTimestamps.isEmpty)
        #expect(doubleTapTimestamps.isEmpty)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(4_000))
        let f5ConsumedInFnMode = trigger.handleKeyEvent(
            isKeyDown: true,
            keyCode: UInt16(kVK_F5),
            modifiers: [.function],
            isRepeat: false,
            at: MonotonicMillis(4_050)
        )
        #expect(!f5ConsumedInFnMode)
        #expect(!trigger.advancePendingHoldTimerIfDue(at: MonotonicMillis(4_400)))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(4_450))
        #expect(downTimestamps.isEmpty)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(5_000))
        _ = trigger.handleKeyEvent(
            isKeyDown: true,
            keyCode: UInt16(kVK_DownArrow),
            modifiers: [.function],
            isRepeat: false,
            at: MonotonicMillis(5_040)
        )
        #expect(!trigger.advancePendingHoldTimerIfDue(at: MonotonicMillis(5_500)))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(5_550))
        #expect(downTimestamps.isEmpty)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(6_000))
        trigger.handleFlagsChanged(keyCode: UInt16(kVK_Shift), modifiers: [.function, .shift], at: MonotonicMillis(6_060))
        #expect(!trigger.advancePendingHoldTimerIfDue(at: MonotonicMillis(6_400)))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(6_450))
        #expect(downTimestamps.isEmpty)

        let probe = ReentrantCallbackProbe()
        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "你好 VoxFlow" },
            onFinalizeUtterance: { "你好 VoxFlow" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        probe.attach(session: session)
        let ctx = AXContextInjector.makeInProcessSelfContextSnapshot()

        let sessionTrigger = GlobalFnTrigger(shortcut: .fnHold)
        sessionTrigger.onTriggerDown = { ts in
            try? session.triggerDown(at: ts, context: ctx)
        }
        sessionTrigger.onTriggerUp = { ts in
            try? session.triggerUp(at: ts)
        }

        sessionTrigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(10_000))
        #expect(session.stateTag == .idle)
        #expect(!session.isMicActive)

        #expect(sessionTrigger.advancePendingHoldTimerIfDue(at: MonotonicMillis(10_260)))
        #expect(session.stateTag == .capturing)
        #expect(session.isMicActive)

        let speechPCM: [Float] = (0..<1_600).map { 0.30 * sinf(Float($0) * 0.18) }
        try speechPCM.withUnsafeBufferPointer { buf in
            try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(10_270))
        }

        sessionTrigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(10_320))
        #expect(session.stateTag == .committedWatch)
        #expect(!session.isMicActive)
        #expect(probe.committedTexts == ["你好 VoxFlow。"])
    }

    @Test(".f5 (kVK_F5 = 96): ignores Fn alone, swallows F5 with auto-repeat during PushToTalk, latches ToggleToTalk on quick tap, and persists in UserDefaults")
    func f5ShortcutHoldAutoRepeatToggleAndPersistence() throws {
        let suiteName = "com.voxflow.tests.shortcut.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer {
            defaults.removePersistentDomain(forName: suiteName)
        }

        #expect(MacTriggerShortcut.load(from: defaults, environment: [:]) == .fnHold)
        #expect(MacTriggerShortcut.load(from: defaults, environment: ["VOXFLOW_TRIGGER_KEY": "f5"]) == .f5)
        #expect(MacTriggerShortcut.load(from: defaults, environment: ["VOXFLOW_TRIGGER_KEY": "right_command"]) == .rightCommand)
        #expect(MacTriggerShortcut.load(from: defaults, environment: ["VOXFLOW_TRIGGER_KEY": "option_space"]) == .optionSpace)

        MacTriggerShortcut.f5.save(to: defaults)
        #expect(MacTriggerShortcut.load(from: defaults, environment: [:]) == .f5)

        let recordedCustom = MacTriggerShortcut.recorded(keyCode: UInt16(kVK_F6), modifierFlags: [.function])
        #expect(recordedCustom == .customKey(keyCode: UInt16(kVK_F6), modifiersRaw: 0, label: "F6"))
        if let recordedCustom {
            recordedCustom.save(to: defaults)
            #expect(MacTriggerShortcut.load(from: defaults, environment: [:]) == recordedCustom)
        }

        let probe = ReentrantCallbackProbe()
        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "testing f5 shortcut" },
            onFinalizeUtterance: { "testing f5 shortcut" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        probe.attach(session: session)
        let ctx = AXContextInjector.makeInProcessSelfContextSnapshot()

        let trigger = GlobalFnTrigger(shortcut: .f5)
        var triggerDownCount = 0
        var triggerUpCount = 0
        var doubleTapCount = 0

        trigger.onTriggerDown = { ts in
            triggerDownCount += 1
            try? session.triggerDown(at: ts, context: ctx)
        }
        trigger.onTriggerUp = { ts in
            triggerUpCount += 1
            try? session.triggerUp(at: ts)
        }
        trigger.onDoubleTap = { ts in
            doubleTapCount += 1
            if session.stateTag == .idle || session.stateTag == .committedWatch {
                try? session.triggerDown(at: ts, context: ctx)
            }
            try? session.doubleTap(at: ts)
        }

        let fnCode = UInt16(kVK_Function)
        let f5Code = UInt16(kVK_F5)
        #expect(f5Code == 96)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(1_000))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(1_090))
        #expect(triggerDownCount == 0)
        #expect(session.stateTag == .idle)

        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [.function], at: MonotonicMillis(2_000))
        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [.function], isRepeat: false, at: MonotonicMillis(2_010)))
        #expect(triggerDownCount == 1)
        #expect(session.stateTag == .capturing)

        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [.function], isRepeat: true, at: MonotonicMillis(2_150)))
        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [.function], isRepeat: true, at: MonotonicMillis(2_240)))
        #expect(triggerDownCount == 1)

        let speechPCM: [Float] = (0..<1_600).map { 0.30 * sinf(Float($0) * 0.18) }
        try speechPCM.withUnsafeBufferPointer { buf in
            try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(2_200))
        }

        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: f5Code, modifiers: [.function], isRepeat: false, at: MonotonicMillis(2_350)))
        trigger.handleFlagsChanged(keyCode: fnCode, modifiers: [], at: MonotonicMillis(2_360))
        #expect(triggerUpCount == 1)
        #expect(session.stateTag == .committedWatch)
        #expect(probe.committedTexts.count == 1)

        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(4_000)))
        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(4_090)))
        let latchedHud = try session.hudSnapshot(at: MonotonicMillis(4_100))
        #expect(session.stateTag == .capturing)
        #expect(latchedHud.triggerMode == .toggleToTalk)

        try speechPCM.withUnsafeBufferPointer { buf in
            try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(4_200))
        }

        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(4_700)))
        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(4_780)))
        #expect(session.stateTag == .committedWatch)
        #expect(probe.committedTexts.count == 2)

        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(6_000)))
        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(6_070)))
        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(6_190)))
        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(6_250)))
        #expect(doubleTapCount == 1)
        let handsFreeHud = try session.hudSnapshot(at: MonotonicMillis(6_260))
        #expect(handsFreeHud.triggerMode == .handsFreeLocked)

        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(6_420)))
        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: f5Code, modifiers: [], isRepeat: false, at: MonotonicMillis(6_490)))
        #expect(session.stateTag == .idle)
    }

    @Test("Fallback SFSpeechRecognizer locale prioritizer normalizes BCP-47 Chinese tags and active Chinese input sources ahead of en-US")
    func speechLocaleNormalizationPrioritizesChineseInputSources() {
        let supported: Set<String> = ["en-US", "en-GB", "zh-CN", "zh-TW", "zh-HK", "ja-JP"]
        let prioritized = CoreMLANERunner.prioritizedSpeechLocaleIdentifiers(
            preferredLanguages: ["en-US", "zh-Hans-US"],
            inputSourceLanguages: ["en", "zh-Hans"],
            supportedLocaleIdentifiers: supported
        )
        #expect(prioritized.first == "zh-CN")
        #expect(prioritized.contains("en-US"))

        let cantonesePrioritized = CoreMLANERunner.prioritizedSpeechLocaleIdentifiers(
            preferredLanguages: ["zh-Hant-HK", "en-US"],
            inputSourceLanguages: [],
            supportedLocaleIdentifiers: supported
        )
        #expect(cantonesePrioritized.first == "zh-HK")

        let taiwanPrioritized = CoreMLANERunner.prioritizedSpeechLocaleIdentifiers(
            preferredLanguages: ["zh-Hant-TW"],
            inputSourceLanguages: [],
            supportedLocaleIdentifiers: supported
        )
        #expect(taiwanPrioritized.first == "zh-TW")
    }
}

@Suite("macOS Zero-Config Multilingual (Mandarin Chinese + English) Local ASR Proof")
struct MacMultilingualASRTests {
    private static func resolveModelsRoot() -> URL {
        if let envDir = ProcessInfo.processInfo.environment["VOXFLOW_MODELS_DIR"],
           !envDir.isEmpty
        {
            return URL(fileURLWithPath: envDir, isDirectory: true)
        }
        var dir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            let candidate = dir.appendingPathComponent("models", isDirectory: true)
            if FileManager.default.fileExists(
                atPath: candidate.appendingPathComponent("sense-voice-int8/model.ncnn.bin").path
            ) {
                return candidate
            }
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path {
                break
            }
            dir = parent
        }
        return dir.appendingPathComponent("models", isDirectory: true)
    }

    private static func loadMono16BitPCM16kHzWAV(_ url: URL) throws -> [Float] {
        let data = try Data(contentsOf: url)
        #expect(data.count > 44)

        func readU32LE(_ offset: Int) -> UInt32 {
            UInt32(data[offset])
                | (UInt32(data[offset + 1]) << 8)
                | (UInt32(data[offset + 2]) << 16)
                | (UInt32(data[offset + 3]) << 24)
        }

        func readU16LE(_ offset: Int) -> UInt16 {
            UInt16(data[offset]) | (UInt16(data[offset + 1]) << 8)
        }

        var cursor = 12
        var channels: UInt16 = 1
        var bitsPerSample: UInt16 = 16
        var pcmSlice: Range<Int>?

        while cursor + 8 <= data.count {
            let chunkID = String(decoding: data[cursor..<(cursor + 4)], as: UTF8.self)
            let chunkSize = Int(readU32LE(cursor + 4))
            let bodyStart = cursor + 8
            let bodyEnd = min(data.count, bodyStart + chunkSize)
            if chunkID == "fmt " && chunkSize >= 16 {
                channels = readU16LE(bodyStart + 2)
                let sampleRate = readU32LE(bodyStart + 4)
                bitsPerSample = readU16LE(bodyStart + 14)
                #expect(sampleRate == 16_000)
                #expect(bitsPerSample == 16)
            } else if chunkID == "data" {
                pcmSlice = bodyStart..<bodyEnd
                break
            }
            cursor = bodyStart + chunkSize + (chunkSize % 2)
        }

        guard let slice = pcmSlice else {
            Issue.record("Missing WAV data chunk in \(url.path)")
            return []
        }

        let chCount = max(1, Int(channels))
        let frameStride = 2 * chCount
        let frameCount = slice.count / frameStride
        var samples = [Float]()
        samples.reserveCapacity(frameCount)

        var idx = slice.lowerBound
        for _ in 0..<frameCount {
            let lo = UInt16(data[idx])
            let hi = UInt16(data[idx + 1])
            let signed = Int16(bitPattern: lo | (hi << 8))
            samples.append(Float(signed) / 32_768.0)
            idx += frameStride
        }
        return samples
    }

    private static func containsChineseHanzi(_ text: String) -> Bool {
        text.unicodeScalars.contains { scalar in
            (0x4E00...0x9FFF).contains(scalar.value)
        }
    }

    @Test("CoreMLANERunner + VoxCoreSession automatically transcribe real Mandarin Chinese and real English WAVs locally with VF_LANG_AUTO")
    func coreMLANERunnerTranscribesRealMandarinAndEnglishWAVs() async throws {
        let modelsRoot = Self.resolveModelsRoot()
        #expect(
            FileManager.default.fileExists(atPath: modelsRoot.appendingPathComponent("sense-voice-int8/model.ncnn.bin").path),
            "Expected multilingual models at \(modelsRoot.path)"
        )

        let emptyCoreMLDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("vf_empty_coreml_\(UUID().uuidString)", isDirectory: true)
        let runner = CoreMLANERunner(
            modelDirectory: emptyCoreMLDir,
            ncnnModelsDirectory: modelsRoot
        )
        #expect(runner.isMultilingualASRActive)

        let probe = ReentrantCallbackProbe()
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        probe.attach(session: session)
        let ctx = await MainActor.run {
            AXContextInjector.makeInProcessSelfContextSnapshot()
        }

        let zhShortURL = modelsRoot.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav")
        let zhShortSamples = try Self.loadMono16BitPCM16kHzWAV(zhShortURL)
        #expect(zhShortSamples.count > 16_000)

        try session.triggerDown(at: MonotonicMillis(1_000), context: ctx)
        var offset = 0
        var clock: UInt64 = 1_050
        while offset < zhShortSamples.count {
            let end = min(offset + 1_600, zhShortSamples.count)
            let chunk = Array(zhShortSamples[offset..<end])
            try chunk.withUnsafeBufferPointer { buf in
                try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(clock))
            }
            offset = end
            clock += 100
        }
        let zhSealStart = DispatchTime.now().uptimeNanoseconds
        try session.triggerUp(at: MonotonicMillis(clock + 300))
        let zhCommitLatencyMs = Double(DispatchTime.now().uptimeNanoseconds &- zhSealStart) / 1_000_000.0

        #expect(probe.committedTexts.count == 1)
        let zhTranscript = probe.committedTexts[0]
        print("[MACOS-ASR zh.wav] stop_to_commit=\(String(format: "%.2f", zhCommitLatencyMs))ms committed='\(zhTranscript)'")
        #expect(Self.containsChineseHanzi(zhTranscript))

        let leiJunURL = modelsRoot.appendingPathComponent("test-wavs/lei-jun-test.wav")
        let leiAllSamples = try Self.loadMono16BitPCM16kHzWAV(leiJunURL)
        let leiStart = min(29 * 16_000, max(0, leiAllSamples.count - 5 * 16_000))
        let leiEnd = min(leiStart + 5 * 16_000, leiAllSamples.count)
        let leiWindow = Array(leiAllSamples[leiStart..<leiEnd])

        clock += 2_000
        try session.triggerDown(at: MonotonicMillis(clock), context: ctx)
        offset = 0
        while offset < leiWindow.count {
            let end = min(offset + 1_600, leiWindow.count)
            let chunk = Array(leiWindow[offset..<end])
            clock += 100
            try chunk.withUnsafeBufferPointer { buf in
                try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(clock))
            }
            offset = end
        }
        let leiSealStart = DispatchTime.now().uptimeNanoseconds
        try session.triggerUp(at: MonotonicMillis(clock + 300))
        let leiCommitLatencyMs = Double(DispatchTime.now().uptimeNanoseconds &- leiSealStart) / 1_000_000.0

        #expect(probe.committedTexts.count == 2)
        let leiTranscript = probe.committedTexts[1]
        print("[MACOS-ASR lei-jun-test.wav @29s..34s] stop_to_commit=\(String(format: "%.2f", leiCommitLatencyMs))ms committed='\(leiTranscript)'")
        #expect(Self.containsChineseHanzi(leiTranscript))

        let obamaURL = modelsRoot.appendingPathComponent("test-wavs/Obama.wav")
        let obamaAllSamples = try Self.loadMono16BitPCM16kHzWAV(obamaURL)
        let obamaStart = min(36 * 16_000, max(0, obamaAllSamples.count - 7 * 16_000))
        let obamaEnd = min(obamaStart + 7 * 16_000, obamaAllSamples.count)
        let obamaWindow = Array(obamaAllSamples[obamaStart..<obamaEnd])

        clock += 2_000
        try session.triggerDown(at: MonotonicMillis(clock), context: ctx)
        offset = 0
        while offset < obamaWindow.count {
            let end = min(offset + 1_600, obamaWindow.count)
            let chunk = Array(obamaWindow[offset..<end])
            clock += 100
            try chunk.withUnsafeBufferPointer { buf in
                try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(clock))
            }
            offset = end
        }
        let obamaSealStart = DispatchTime.now().uptimeNanoseconds
        try session.triggerUp(at: MonotonicMillis(clock + 300))
        let obamaCommitLatencyMs = Double(DispatchTime.now().uptimeNanoseconds &- obamaSealStart) / 1_000_000.0

        #expect(probe.committedTexts.count == 3)
        let obamaTranscript = probe.committedTexts[2]
        print("[MACOS-ASR Obama.wav @36s..43s] stop_to_commit=\(String(format: "%.2f", obamaCommitLatencyMs))ms committed='\(obamaTranscript)'")
        let lowerObama = obamaTranscript.lowercased()
        let asciiLetters = lowerObama.utf8.filter { $0 >= 97 && $0 <= 122 }.count
        #expect(asciiLetters >= 15)
        #expect(lowerObama.contains("america") || lowerObama.contains("and") || lowerObama.contains("that") || lowerObama.contains("so"))
    }
}
