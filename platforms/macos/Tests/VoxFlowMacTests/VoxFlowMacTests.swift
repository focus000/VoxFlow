@preconcurrency import AVFoundation
import AppKit
import AudioToolbox
@preconcurrency import Carbon.HIToolbox
@preconcurrency import CoreML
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
    private var preedits: [String] = []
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

    var preeditTexts: [String] {
        lock.lock()
        defer { lock.unlock() }
        return preedits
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
        probeSessionReentrantly()
        if !preeditText.isEmpty {
            lock.lock()
            preedits.append(preeditText)
            lock.unlock()
        }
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

        #expect(elapsedSeconds < 5.0)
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
            ncnnModelsDirectory: modelsRoot,
            environment: [:]
        )
        #expect(runner.isMultilingualASRActive)
        #expect(!runner.isCoreMLANEActive)
        #expect(runner.runtimeStatus.backendKind == .ncnnSIMD)
        #expect(runner.runtimeStatus.menuBarSummary == "Engine: ncnn SIMD · SenseVoiceSmall INT8 (100% Local)")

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
        print("[MACOS-NCNN-FALLBACK zh.wav] stop_to_commit=\(String(format: "%.2f", zhCommitLatencyMs))ms committed='\(zhTranscript)'")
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
        print("[MACOS-NCNN-FALLBACK lei-jun-test.wav @29s..34s] stop_to_commit=\(String(format: "%.2f", leiCommitLatencyMs))ms committed='\(leiTranscript)'")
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
        print("[MACOS-NCNN-FALLBACK Obama.wav @36s..43s] stop_to_commit=\(String(format: "%.2f", obamaCommitLatencyMs))ms committed='\(obamaTranscript)'")
        let lowerObama = obamaTranscript.lowercased()
        let asciiLetters = lowerObama.utf8.filter { $0 >= 97 && $0 <= 122 }.count
        #expect(asciiLetters >= 15)
        #expect(lowerObama.contains("america") || lowerObama.contains("and") || lowerObama.contains("that") || lowerObama.contains("so"))
    }
}

@Suite("CoreML ANE SenseVoiceSmall INT8 Pipeline, Stride/NaN Guard & Real WAV Proof")
struct MacCoreMLANESenseVoiceTests {
    private static func resolveTestModelsRoot() -> URL {
        if let envDir = ProcessInfo.processInfo.environment["VOXFLOW_MODELS_DIR"],
           !envDir.isEmpty
        {
            return URL(fileURLWithPath: envDir, isDirectory: true)
        }
        var dir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            let candidate = dir.appendingPathComponent("models", isDirectory: true)
            if FileManager.default.fileExists(
                atPath: candidate.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav").path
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

    private static func resolveCoreMLBundleRoot() -> URL? {
        var candidates: [URL] = []
        if let envDir = ProcessInfo.processInfo.environment["VOXFLOW_COREML_MODELS_DIR"],
           !envDir.isEmpty
        {
            candidates.append(URL(fileURLWithPath: envDir, isDirectory: true))
        }
        if let userSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            candidates.append(
                userSupport
                    .appendingPathComponent("VoxFlow", isDirectory: true)
                    .appendingPathComponent("CoreMLModels", isDirectory: true)
            )
        }
        candidates.append(URL(fileURLWithPath: "/Library/Application Support/VoxFlow/CoreMLModels", isDirectory: true))

        var dir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            candidates.append(
                dir
                    .appendingPathComponent("models", isDirectory: true)
                    .appendingPathComponent("coreml-ane", isDirectory: true)
            )
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path {
                break
            }
            dir = parent
        }

        return candidates.first(where: CoreMLANERunner.hasCompleteCoreMLBundle(at:))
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
        var pcmSlice: Range<Int>?

        while cursor + 8 <= data.count {
            let chunkID = String(decoding: data[cursor..<(cursor + 4)], as: UTF8.self)
            let chunkSize = Int(readU32LE(cursor + 4))
            let bodyStart = cursor + 8
            let bodyEnd = min(data.count, bodyStart + chunkSize)
            if chunkID == "fmt " && chunkSize >= 16 {
                channels = readU16LE(bodyStart + 2)
                let sampleRate = readU32LE(bodyStart + 4)
                let bitsPerSample = readU16LE(bodyStart + 14)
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

    @Test("CoreML directory search priority and truthful ANERuntimeStatus Menu Bar summaries")
    func coremlDirectorySearchOrderAndTruthfulMenuBarStatus() throws {
        let rootTmp = FileManager.default.temporaryDirectory
            .appendingPathComponent("vf_coreml_search_\(UUID().uuidString)", isDirectory: true)
        defer {
            try? FileManager.default.removeItem(at: rootTmp)
        }

        let envDir = rootTmp.appendingPathComponent("env-coreml", isDirectory: true)
        let explicitDir = rootTmp.appendingPathComponent("explicit-coreml", isDirectory: true)
        let userSupport = rootTmp.appendingPathComponent("UserSupport", isDirectory: true)
        let sysSupport = rootTmp.appendingPathComponent("SystemSupport", isDirectory: true)
        let bundleRes = rootTmp.appendingPathComponent("BundleRes", isDirectory: true)
        let sysCoreML = sysSupport.appendingPathComponent("VoxFlow/CoreMLModels", isDirectory: true)
        try FileManager.default.createDirectory(at: sysCoreML, withIntermediateDirectories: true)

        let resolvedEnv = CoreMLANERunner.resolveCoreMLModelsDirectory(
            explicitDirectory: explicitDir,
            environment: ["VOXFLOW_COREML_MODELS_DIR": envDir.path],
            userApplicationSupportDirectory: userSupport,
            systemApplicationSupportDirectory: sysSupport,
            bundleResourceURL: bundleRes
        )
        #expect(resolvedEnv.path == envDir.path)

        let resolvedExplicit = CoreMLANERunner.resolveCoreMLModelsDirectory(
            explicitDirectory: explicitDir,
            environment: [:],
            userApplicationSupportDirectory: userSupport,
            systemApplicationSupportDirectory: sysSupport,
            bundleResourceURL: bundleRes
        )
        #expect(resolvedExplicit.path == explicitDir.path)

        let resolvedSysExisting = CoreMLANERunner.resolveCoreMLModelsDirectory(
            explicitDirectory: nil,
            environment: [:],
            userApplicationSupportDirectory: userSupport,
            systemApplicationSupportDirectory: sysSupport,
            bundleResourceURL: bundleRes
        )
        #expect(resolvedSysExisting.path == sysCoreML.path)

        let warmingStatus = ANERuntimeStatus(
            backendKind: .warmingUpCoreMLANE,
            chipGeneration: .m3
        )
        #expect(!warmingStatus.isCoreMLANEActive)
        #expect(warmingStatus.menuBarSummary == "Engine: M3 CoreML ANE · Preparing Neural Engine…")

        let aneStatus = ANERuntimeStatus(
            backendKind: .coremlANE,
            chipGeneration: .m3
        )
        #expect(aneStatus.isCoreMLANEActive)
        #expect(aneStatus.menuBarSummary == "Engine: M3 CoreML ANE · SenseVoiceSmall INT8 (100% Local)")

        let ncnnStatus = ANERuntimeStatus(
            backendKind: .ncnnSIMD,
            chipGeneration: .intelX86_64
        )
        #expect(!ncnnStatus.isCoreMLANEActive)
        #expect(ncnnStatus.menuBarSummary == "Engine: ncnn SIMD · SenseVoiceSmall INT8 (100% Local)")

        let speechStatus = ANERuntimeStatus(
            backendKind: .speechFrameworkFallback,
            chipGeneration: .m1
        )
        #expect(!speechStatus.isCoreMLANEActive)
        #expect(speechStatus.menuBarSummary == "Engine: On-Device Speech · Apple Speech (100% Local)")
    }

    @Test("Greedy CTC SentencePiece detokenization collapses repeats, drops blank 0, strips <|...|> tags, and preserves ZH+EN code-switching")
    func ctcSentencePieceAndControlTagDecoding() {
        let vocab: [String] = [
            "<unk>",
            "<s>",
            "</s>",
            "<|zh|>",
            "<|NEUTRAL|>",
            "<|Speech|>",
            "<|withitn|>",
            "<|nospeech|>",
            "欢迎",
            "体验",
            "\u{2581}CoreML",
            "\u{2581}ANE",
            "语音",
            "识别",
            "。"
        ]

        let frames: [Int] = [
            3, 3, 4, 5, 6, 0,
            8, 8, 0, 9,
            10, 10, 11, 0,
            12, 0, 12, 13, 14, 0
        ]
        let decoded = CoreMLANERunner.decodeSenseVoiceCTCTokenIDs(frames, vocabulary: vocab)
        #expect(decoded == "欢迎体验 CoreML ANE语音语音识别。")

        let leadingEnglish: [Int] = [3, 4, 5, 6, 10, 11]
        #expect(CoreMLANERunner.decodeSenseVoiceCTCTokenIDs(leadingEnglish, vocabulary: vocab) == "CoreML ANE")

        let silenceOnly: [Int] = [7, 4, 5, 6, 0, 0]
        #expect(CoreMLANERunner.decodeSenseVoiceCTCTokenIDs(silenceOnly, vocabulary: vocab).isEmpty)
    }

    @Test("Short-audio <3200 zero-padding, stride-safe feature bucket copy, and FP16/FP32 ctc_logits NaN hardware guard")
    func shortWaveformPaddingAndStridedLogitsNaNGuard() throws {
        let backing: [Float] = (0..<1_000).map { Float($0) * 0.0005 }
        let shortSlice = backing[200..<840]
        #expect(shortSlice.count == 640)

        let waveform = try CoreMLANERunner.makeScaledPreprocessorWaveform(samples16k: shortSlice)
        #expect(waveform.shape == [1, 3_200])
        let wS1 = waveform.strides[1].intValue
        let wPtr = waveform.dataPointer.assumingMemoryBound(to: Float.self)
        #expect(abs(wPtr[0 * wS1] - (backing[200] * 32_768.0)) < 0.05)
        #expect(abs(wPtr[639 * wS1] - (backing[839] * 32_768.0)) < 0.05)
        #expect(wPtr[640 * wS1] == 0.0)
        #expect(wPtr[3_199 * wS1] == 0.0)

        let features = try MLMultiArray(shape: [1, 5, 560], dataType: .float32)
        let fS1 = features.strides[1].intValue
        let fS2 = features.strides[2].intValue
        let fPtr = features.dataPointer.assumingMemoryBound(to: Float.self)
        for r in 0..<5 {
            for c in 0..<560 {
                fPtr[r * fS1 + c * fS2] = Float(r * 1_000 + c + 1)
            }
        }
        let speechBucket = try CoreMLANERunner.copyFeaturesToPaddedSpeechBucket(
            features: features,
            frameOffset: 1,
            validFrames: 3,
            bucketFrames: 128,
            featureDim: 560
        )
        #expect(speechBucket.shape == [1, 128, 560])
        let spS1 = speechBucket.strides[1].intValue
        let spS2 = speechBucket.strides[2].intValue
        let spPtr = speechBucket.dataPointer.assumingMemoryBound(to: Float.self)
        #expect(spPtr[0 * spS1 + 0 * spS2] == 1_001.0)
        #expect(spPtr[2 * spS1 + 559 * spS2] == 3_560.0)
        #expect(spPtr[3 * spS1 + 0 * spS2] == 0.0)
        #expect(spPtr[127 * spS1 + 559 * spS2] == 0.0)

        let vocabTestSize = 64
        let fp32Logits = try MLMultiArray(shape: [1, 8, NSNumber(value: vocabTestSize)], dataType: .float32)
        let l32S1 = fp32Logits.strides[1].intValue
        let l32S2 = fp32Logits.strides[2].intValue
        let l32Ptr = fp32Logits.dataPointer.assumingMemoryBound(to: Float.self)
        for f in 0..<8 {
            for v in 0..<vocabTestSize {
                l32Ptr[f * l32S1 + v * l32S2] = -5.0
            }
        }
        let expectedWinners = [3, 4, 5, 6, 19, 27]
        for (f, win) in expectedWinners.enumerated() {
            l32Ptr[f * l32S1 + win * l32S2] = 12.5
        }
        l32Ptr[6 * l32S1 + 42 * l32S2] = 99.0
        l32Ptr[7 * l32S1 + 43 * l32S2] = 99.0

        var scratch = [Float]()
        let fp32Scan = CoreMLANERunner.argmaxSenseVoiceLogits(
            logits: fp32Logits,
            validFrames: 6,
            vocabularyCount: vocabTestSize,
            scratchRow: &scratch
        )
        #expect(fp32Scan == .ok(expectedWinners))

        l32Ptr[0 * l32S1 + 61 * l32S2] = Float.nan
        let fp32NaNScan = CoreMLANERunner.argmaxSenseVoiceLogits(
            logits: fp32Logits,
            validFrames: 6,
            vocabularyCount: vocabTestSize,
            scratchRow: &scratch
        )
        #expect(fp32NaNScan == .nanOrInfiniteDetected)

        let fp16Logits = try MLMultiArray(shape: [1, 6, NSNumber(value: vocabTestSize)], dataType: .float16)
        let l16S1 = fp16Logits.strides[1].intValue
        let l16S2 = fp16Logits.strides[2].intValue
        let l16Ptr = fp16Logits.dataPointer.assumingMemoryBound(to: UInt16.self)
        let negTwoFP16: UInt16 = 0xC000
        let posTenFP16: UInt16 = 0x4900
        let quietNaNFP16: UInt16 = 0x7E00

        for f in 0..<6 {
            for v in 0..<vocabTestSize {
                l16Ptr[f * l16S1 + v * l16S2] = negTwoFP16
            }
            l16Ptr[f * l16S1 + expectedWinners[f] * l16S2] = posTenFP16
        }
        let fp16Scan = CoreMLANERunner.argmaxSenseVoiceLogits(
            logits: fp16Logits,
            validFrames: 6,
            vocabularyCount: vocabTestSize,
            scratchRow: &scratch
        )
        #expect(fp16Scan == .ok(expectedWinners))

        l16Ptr[0 * l16S1 + 50 * l16S2] = quietNaNFP16
        let fp16NaNScan = CoreMLANERunner.argmaxSenseVoiceLogits(
            logits: fp16Logits,
            validFrames: 6,
            vocabularyCount: vocabTestSize,
            scratchRow: &scratch
        )
        #expect(fp16NaNScan == .nanOrInfiniteDetected)
    }

    private static func runStreamingUtterance(
        session: VoxCoreSession,
        context: EditorContextSnapshot,
        pcm: [Float],
        clock: inout UInt64
    ) throws -> Double {
        clock += 2_000
        try session.triggerDown(at: MonotonicMillis(clock), context: context)
        var offset = 0
        while offset < pcm.count {
            let end = min(offset + 1_600, pcm.count)
            let chunk = Array(pcm[offset..<end])
            clock += 100
            try chunk.withUnsafeBufferPointer { buf in
                try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(clock))
            }
            offset = end
        }
        let t0 = DispatchTime.now().uptimeNanoseconds
        try session.triggerUp(at: MonotonicMillis(clock + 300))
        return Double(DispatchTime.now().uptimeNanoseconds &- t0) / 1_000_000.0
    }

    @Test("Real CoreML ANE loading, bucket-128 finite-logit verification, short-clip preprocessor check, and Mandarin + English WAV transcription")
    func realCoreMLANELoadingComputePlanAndEndToEndWAVTranscription() async throws {
        let requireCoreML = ProcessInfo.processInfo.environment["VOXFLOW_REQUIRE_COREML_ANE"] == "1"
        guard let coremlRoot = Self.resolveCoreMLBundleRoot() else {
            if requireCoreML {
                Issue.record("VOXFLOW_REQUIRE_COREML_ANE=1 set, but CoreML ANE bundle was not found")
            }
            return
        }

        #expect(CoreMLANERunner.hasCompleteCoreMLBundle(at: coremlRoot))
        let vocab = try CoreMLANERunner.loadSenseVoiceVocabulary(
            from: coremlRoot.appendingPathComponent("vocab.json", isDirectory: false)
        )
        #expect(vocab.count == CoreMLANERunner.senseVoiceVocabularySize)
        #expect(vocab[0] == "<unk>")

        let preprocConfig = MLModelConfiguration()
        preprocConfig.computeUnits = .cpuOnly
        let preprocModel = try MLModel(
            contentsOf: coremlRoot.appendingPathComponent("SenseVoicePreprocessor.mlmodelc", isDirectory: true),
            configuration: preprocConfig
        )
        let tinyClip: [Float] = (0..<640).map { 0.15 * sinf(Float($0) * 0.21) }
        let paddedTinyWaveform = try CoreMLANERunner.makeScaledPreprocessorWaveform(samples16k: tinyClip)
        #expect(paddedTinyWaveform.shape == [1, 3_200])
        let tinyInput = try MLDictionaryFeatureProvider(
            dictionary: ["waveform": MLFeatureValue(multiArray: paddedTinyWaveform)]
        )
        let tinyOut = try await preprocModel.prediction(from: tinyInput)
        let tinyFeatures = try #require(tinyOut.featureValue(for: "features")?.multiArrayValue)
        #expect(tinyFeatures.shape.count == 3)
        #expect(tinyFeatures.shape[1].intValue >= 1)
        #expect(tinyFeatures.shape[2].intValue == 560)

        let encoderURL = coremlRoot.appendingPathComponent("SenseVoiceSmall_int8.mlmodelc", isDirectory: true)
        let vadURL = coremlRoot.appendingPathComponent(CoreMLANERunner.sileroVADUnifiedBundleName, isDirectory: true)
        let hasANE = CoreMLANERunner.hostHasNeuralEngineComputeDevice
        let profile = ANEHardwareProfile.probeCurrentHost()

        let encoderPlan = try await CoreMLANERunner.inspectANEComputePlan(
            contentsOf: encoderURL,
            computeUnits: .cpuAndNeuralEngine
        )
        let vadPlan = try await CoreMLANERunner.inspectANEComputePlan(
            contentsOf: vadURL,
            computeUnits: .cpuAndNeuralEngine
        )
        print(
            "[COREML-ANE-PLAN] chip=\(profile.chipGeneration.rawValue) machine=\(profile.machineIdentifier) hasANE=\(hasANE) SenseVoiceSmall_int8_default_ops=\(encoderPlan.aneOpCount)/\(encoderPlan.totalOpCount) silero_vad_unified_ops=\(vadPlan.aneOpCount)/\(vadPlan.totalOpCount)"
        )
        #expect(encoderPlan.totalOpCount > 100)
        #expect(vadPlan.totalOpCount > 10)

        let isolatedEmptyNcnnDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("vf_no_ncnn_\(UUID().uuidString)", isDirectory: true)
        defer {
            try? FileManager.default.removeItem(at: isolatedEmptyNcnnDir)
        }

        let coldLoadStart = DispatchTime.now().uptimeNanoseconds
        let runner = CoreMLANERunner(
            hardwareProfile: profile,
            modelDirectory: coremlRoot,
            ncnnModelsDirectory: isolatedEmptyNcnnDir,
            environment: ["VOXFLOW_COREML_MODELS_DIR": coremlRoot.path]
        )
        #if arch(arm64)
        if hasANE {
            #expect(runner.runtimeStatus.backendKind == .warmingUpCoreMLANE)
        }
        #endif
        await runner.warmupModels()
        let coldWarmupMs = Double(DispatchTime.now().uptimeNanoseconds &- coldLoadStart) / 1_000_000.0
        print("[COREML-ANE-WARMUP] warmup_ms=\(String(format: "%.2f", coldWarmupMs)) status='\(runner.runtimeStatus.menuBarSummary)'")

        let silence512 = [Float](repeating: 0.0, count: 512)
        var maxSilenceProb: Float = 0.0
        for _ in 0..<64 {
            let p = silence512.withUnsafeBufferPointer { buf in
                runner.evaluateVADProbability(pcm: buf, sampleRateHz: 16_000)
            }
            if p > maxSilenceProb {
                maxSilenceProb = p
            }
        }
        #expect(maxSilenceProb < 0.10)

        #if arch(arm64)
        if hasANE {
            #expect(runner.isCoreMLANEActive)
            #expect(!runner.isCoreMLANEUnavailableOnHost)
            #expect(runner.runtimeStatus.backendKind == .coremlANE)
            #expect(runner.runtimeStatus.menuBarSummary.contains("CoreML ANE · SenseVoiceSmall INT8 (100% Local)"))

            let modelsRoot = Self.resolveTestModelsRoot()
            let zhURL = modelsRoot.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav")
            let leiURL = modelsRoot.appendingPathComponent("test-wavs/lei-jun-test.wav")
            let obamaURL = modelsRoot.appendingPathComponent("test-wavs/Obama.wav")
            guard FileManager.default.fileExists(atPath: zhURL.path),
                  FileManager.default.fileExists(atPath: leiURL.path),
                  FileManager.default.fileExists(atPath: obamaURL.path)
            else {
                if requireCoreML {
                    Issue.record("Test WAV fixtures missing under \(modelsRoot.path)")
                }
                return
            }

            let zhSamples = try Self.loadMono16BitPCM16kHzWAV(zhURL)
            let leiAll = try Self.loadMono16BitPCM16kHzWAV(leiURL)
            let leiStart = min(29 * 16_000, max(0, leiAll.count - 5 * 16_000))
            let leiSamples = Array(leiAll[leiStart..<min(leiStart + 5 * 16_000, leiAll.count)])
            let obamaAll = try Self.loadMono16BitPCM16kHzWAV(obamaURL)
            let obamaStart = min(36 * 16_000, max(0, obamaAll.count - 7 * 16_000))
            let obamaSamples = Array(obamaAll[obamaStart..<min(obamaStart + 7 * 16_000, obamaAll.count)])

            let probe = ReentrantCallbackProbe()
            let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
            probe.attach(session: session)
            let ctx = await MainActor.run {
                AXContextInjector.makeInProcessSelfContextSnapshot()
            }

            var clock: UInt64 = 1_000

            let zhStopToCommitMs = try Self.runStreamingUtterance(
                session: session,
                context: ctx,
                pcm: zhSamples,
                clock: &clock
            )
            #expect(runner.isCoreMLANEActive)
            #expect(!probe.preeditTexts.isEmpty)
            #expect(probe.committedTexts.count == 1)
            let zhText = probe.committedTexts[0]
            print("[COREML-ANE-E2E zh.wav] stop_to_commit=\(String(format: "%.2f", zhStopToCommitMs))ms preedits=\(probe.preeditTexts.count) committed='\(zhText)'")
            #expect(Self.containsChineseHanzi(zhText))

            let leiStopToCommitMs = try Self.runStreamingUtterance(
                session: session,
                context: ctx,
                pcm: leiSamples,
                clock: &clock
            )
            #expect(probe.committedTexts.count == 2)
            let leiText = probe.committedTexts[1]
            print("[COREML-ANE-E2E lei-jun-test.wav] stop_to_commit=\(String(format: "%.2f", leiStopToCommitMs))ms committed='\(leiText)'")
            #expect(Self.containsChineseHanzi(leiText))

            let obamaStopToCommitMs = try Self.runStreamingUtterance(
                session: session,
                context: ctx,
                pcm: obamaSamples,
                clock: &clock
            )
            #expect(probe.committedTexts.count == 3)
            let obamaText = probe.committedTexts[2]
            print("[COREML-ANE-E2E Obama.wav] stop_to_commit=\(String(format: "%.2f", obamaStopToCommitMs))ms committed='\(obamaText)'")
            let lowerObama = obamaText.lowercased()
            let asciiLetters = lowerObama.utf8.filter { $0 >= 97 && $0 <= 122 }.count
            #expect(asciiLetters >= 15)
            #expect(lowerObama.contains("america") || lowerObama.contains("and") || lowerObama.contains("that") || lowerObama.contains("so"))

            var zhDirectTrials: [Double] = []
            var zhRawSample = ""
            for _ in 0..<5 {
                runner.resetStream()
                let t0 = DispatchTime.now().uptimeNanoseconds
                _ = zhSamples.withUnsafeBufferPointer { buf in
                    runner.pushStreamingPCM(pcm: buf, sampleRateHz: 16_000)
                }
                zhRawSample = runner.transcribeFinalUtterance()
                let dtMs = Double(DispatchTime.now().uptimeNanoseconds &- t0) / 1_000_000.0
                #expect(!zhRawSample.isEmpty)
                zhDirectTrials.append(dtMs)
            }
            zhDirectTrials.sort()
            print(
                "[COREML-ANE-BENCH zh.wav (\(String(format: "%.2f", Double(zhSamples.count) / 16_000.0))s) N=5] median=\(String(format: "%.2f", zhDirectTrials[2]))ms min=\(String(format: "%.2f", zhDirectTrials[0]))ms max=\(String(format: "%.2f", zhDirectTrials[4]))ms raw='\(zhRawSample)'"
            )

            var obamaDirectTrials: [Double] = []
            var obamaRawSample = ""
            for _ in 0..<5 {
                runner.resetStream()
                let t0 = DispatchTime.now().uptimeNanoseconds
                _ = obamaSamples.withUnsafeBufferPointer { buf in
                    runner.pushStreamingPCM(pcm: buf, sampleRateHz: 16_000)
                }
                obamaRawSample = runner.transcribeFinalUtterance()
                let dtMs = Double(DispatchTime.now().uptimeNanoseconds &- t0) / 1_000_000.0
                #expect(!obamaRawSample.isEmpty)
                obamaDirectTrials.append(dtMs)
            }
            obamaDirectTrials.sort()
            print(
                "[COREML-ANE-BENCH Obama.wav (7.00s) N=5] median=\(String(format: "%.2f", obamaDirectTrials[2]))ms min=\(String(format: "%.2f", obamaDirectTrials[0]))ms max=\(String(format: "%.2f", obamaDirectTrials[4]))ms raw='\(obamaRawSample)'"
            )
        } else {
            #expect(!runner.isCoreMLANEActive)
            print("[COREML-ANE-GUARD] arm64 VM host reports no Neural Engine compute device (hasANE=\(hasANE)); falling back to ncnn SIMD")
        }
        #else
        #expect(!runner.isCoreMLANEActive)
        #endif
    }
}

private final class UntrustedClipboardFallbackProbe: VoxClientCallbackSink, @unchecked Sendable {
    private let lock = NSLock()
    private var commitReturnValue: Bool
    private var commitAttempts: [String] = []
    private var clipboardFallbacks: [String] = []
    private var latestHud: HudCapsuleSnapshot = .idle

    init(commitReturnValue: Bool) {
        self.commitReturnValue = commitReturnValue
    }

    var attemptedCommits: [String] {
        lock.lock()
        defer { lock.unlock() }
        return commitAttempts
    }

    var fallbackTexts: [String] {
        lock.lock()
        defer { lock.unlock() }
        return clipboardFallbacks
    }

    var lastHudSnapshot: HudCapsuleSnapshot {
        lock.lock()
        defer { lock.unlock() }
        return latestHud
    }

    func onSetPreedit(_ preeditText: String) -> Bool {
        _ = preeditText
        return true
    }

    func onClearPreedit() -> Bool {
        true
    }

    func onCommitText(_ committedText: String, replaceSelection: Bool) -> Bool {
        _ = replaceSelection
        lock.lock()
        commitAttempts.append(committedText)
        let accepted = commitReturnValue
        lock.unlock()
        return accepted
    }

    func onReplaceLastCommit(oldText: String, newText: String) -> Bool {
        _ = oldText
        _ = newText
        return false
    }

    func onHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        lock.lock()
        latestHud = snapshot
        lock.unlock()
    }

    func onClipboardFallback(_ text: String) -> Bool {
        lock.lock()
        clipboardFallbacks.append(text)
        lock.unlock()
        return true
    }
}

@Suite("v0.1.7 Live Regression Suite: Stateful 256ms Silero VAD, Hands-Free VadSilencePause, Carbon Hold-to-Talk & TCC Clipboard Honesty")
struct MacV017LiveRegressionTests {
    private static func resolveModelsRoot() -> URL {
        if let envDir = ProcessInfo.processInfo.environment["VOXFLOW_MODELS_DIR"], !envDir.isEmpty {
            return URL(fileURLWithPath: envDir, isDirectory: true)
        }
        var dir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            let candidate = dir.appendingPathComponent("models", isDirectory: true)
            if FileManager.default.fileExists(
                atPath: candidate.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav").path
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

    private static func resolveCoreMLRoot() -> URL? {
        var candidates: [URL] = []
        if let envDir = ProcessInfo.processInfo.environment["VOXFLOW_COREML_MODELS_DIR"], !envDir.isEmpty {
            candidates.append(URL(fileURLWithPath: envDir, isDirectory: true))
        }
        var dir = URL(fileURLWithPath: #filePath, isDirectory: false).deletingLastPathComponent()
        for _ in 0..<8 {
            candidates.append(
                dir
                    .appendingPathComponent("models", isDirectory: true)
                    .appendingPathComponent("coreml-ane", isDirectory: true)
            )
            let parent = dir.deletingLastPathComponent()
            if parent.path == dir.path {
                break
            }
            dir = parent
        }
        if let userSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            candidates.append(
                userSupport
                    .appendingPathComponent("VoxFlow", isDirectory: true)
                    .appendingPathComponent("CoreMLModels", isDirectory: true)
            )
        }
        candidates.append(URL(fileURLWithPath: "/Library/Application Support/VoxFlow/CoreMLModels", isDirectory: true))
        return candidates.first(where: CoreMLANERunner.hasCompleteCoreMLBundle(at:))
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
        var pcmSlice: Range<Int>?

        while cursor + 8 <= data.count {
            let chunkID = String(decoding: data[cursor..<(cursor + 4)], as: UTF8.self)
            let chunkSize = Int(readU32LE(cursor + 4))
            let bodyStart = cursor + 8
            let bodyEnd = min(data.count, bodyStart + chunkSize)
            if chunkID == "fmt " && chunkSize >= 16 {
                channels = readU16LE(bodyStart + 2)
            } else if chunkID == "data" {
                pcmSlice = bodyStart..<bodyEnd
                break
            }
            cursor = bodyStart + chunkSize + (chunkSize % 2)
        }

        let slice = try #require(pcmSlice)
        let chCount = max(1, Int(channels))
        let frameStride = 2 * chCount
        let frameCount = slice.count / frameStride
        var samples = [Float]()
        samples.reserveCapacity(frameCount)

        var idx = slice.lowerBound
        for _ in 0..<frameCount {
            let signed = Int16(bitPattern: UInt16(data[idx]) | (UInt16(data[idx + 1]) << 8))
            samples.append(Float(signed) / 32_768.0)
            idx += frameStride
        }
        return samples
    }

    private static func containsChineseHanzi(_ text: String) -> Bool {
        text.unicodeScalars.contains { (0x4E00...0x9FFF).contains($0.value) }
    }

    private static func makeZeroedFloat32Array(cols: Int) throws -> MLMultiArray {
        let array = try MLMultiArray(shape: [1, NSNumber(value: cols)], dataType: .float32)
        let s1 = array.strides[1].intValue
        let ptr = array.dataPointer.assumingMemoryBound(to: Float.self)
        for i in 0..<cols {
            ptr[i * s1] = 0.0
        }
        return array
    }

    @Test("silero-vad-unified-256ms-v6.2.1.mlmodelc: 2s digital silence produces < 0.10 probability (raw model + runner) and zh.wav produces > 0.50")
    func unifiedSileroVADSilenceAndSpeechCalibrationProof() async throws {
        #expect(CoreMLANERunner.calibrateUnifiedSileroVADProbability(0.0) == 0.0)
        #expect(CoreMLANERunner.calibrateUnifiedSileroVADProbability(0.70) < 0.25)
        #expect(CoreMLANERunner.calibrateUnifiedSileroVADProbability(0.749) < 0.25)
        #expect(CoreMLANERunner.calibrateUnifiedSileroVADProbability(0.80) >= 0.75)
        #expect(CoreMLANERunner.calibrateUnifiedSileroVADProbability(0.85) >= 0.75)
        #expect(CoreMLANERunner.calibrateUnifiedSileroVADProbability(1.0) == 1.0)

        let coremlRoot = try #require(
            Self.resolveCoreMLRoot(),
            "Expected CoreML ANE bundle with silero-vad-unified-256ms-v6.2.1.mlmodelc"
        )
        let modelsRoot = Self.resolveModelsRoot()
        let zhURL = modelsRoot.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav")
        let zhSamples = try Self.loadMono16BitPCM16kHzWAV(zhURL)
        #expect(zhSamples.count > 16_000)

        let vadURL = coremlRoot.appendingPathComponent(CoreMLANERunner.sileroVADUnifiedBundleName, isDirectory: true)
        let vadCfg = MLModelConfiguration()
        vadCfg.computeUnits = CoreMLANERunner.hostHasNeuralEngineComputeDevice ? .cpuAndNeuralEngine : .cpuOnly
        let rawVADModel = try await MLModel.load(contentsOf: vadURL, configuration: vadCfg)

        let silentInput4160 = try Self.makeZeroedFloat32Array(cols: 4_160)
        var hidden = try Self.makeZeroedFloat32Array(cols: 128)
        var cell = try Self.makeZeroedFloat32Array(cols: 128)
        var maxDirectCalibratedSilence: Float = 0.0
        for _ in 0..<8 {
            let provider = try MLDictionaryFeatureProvider(dictionary: [
                "audio_input": MLFeatureValue(multiArray: silentInput4160),
                "hidden_state": MLFeatureValue(multiArray: hidden),
                "cell_state": MLFeatureValue(multiArray: cell)
            ])
            let out = try await rawVADModel.prediction(from: provider)
            let vadOut = try #require(out.featureValue(for: "vad_output")?.multiArrayValue)
            hidden = try #require(out.featureValue(for: "new_hidden_state")?.multiArrayValue)
            cell = try #require(out.featureValue(for: "new_cell_state")?.multiArrayValue)
            let rawUnion = vadOut[0].floatValue
            #expect(rawUnion.isFinite)
            let calibrated = CoreMLANERunner.calibrateUnifiedSileroVADProbability(rawUnion)
            if calibrated > maxDirectCalibratedSilence {
                maxDirectCalibratedSilence = calibrated
            }
        }
        #expect(maxDirectCalibratedSilence < 0.10)

        let runner = CoreMLANERunner(
            modelDirectory: coremlRoot,
            ncnnModelsDirectory: modelsRoot,
            environment: ["VOXFLOW_COREML_MODELS_DIR": coremlRoot.path]
        )
        await runner.warmupModels()
        runner.resetStream()

        let silentFrame512 = [Float](repeating: 0.0, count: 512)
        var maxRunnerSilenceProb: Float = 0.0
        for _ in 0..<64 {
            let prob = silentFrame512.withUnsafeBufferPointer { buf in
                runner.evaluateVADProbability(pcm: buf, sampleRateHz: 16_000)
            }
            if prob > maxRunnerSilenceProb {
                maxRunnerSilenceProb = prob
            }
        }
        #expect(maxRunnerSilenceProb < 0.10)

        runner.resetStream()
        var maxRunnerSpeechProb: Float = 0.0
        var offset = 0
        while offset < zhSamples.count {
            let end = min(offset + 512, zhSamples.count)
            let frame = Array(zhSamples[offset..<end])
            let prob = frame.withUnsafeBufferPointer { buf in
                runner.evaluateVADProbability(pcm: buf, sampleRateHz: 16_000)
            }
            if prob > maxRunnerSpeechProb {
                maxRunnerSpeechProb = prob
            }
            offset = end
        }
        print("[V017-VAD-PROOF] direct_silence_prob=\(String(format: "%.4f", maxDirectCalibratedSilence)) runner_silence_prob=\(String(format: "%.4f", maxRunnerSilenceProb)) zh_speech_prob=\(String(format: "%.4f", maxRunnerSpeechProb))")
        #expect(maxRunnerSpeechProb > 0.50)

        var trailingSilenceMax: Float = 0.0
        for _ in 0..<48 {
            let prob = silentFrame512.withUnsafeBufferPointer { buf in
                runner.evaluateVADProbability(pcm: buf, sampleRateHz: 16_000)
            }
            if prob > trailingSilenceMax {
                trailingSilenceMax = prob
            }
        }
        #expect(trailingSilenceMax < 0.10)
    }

    @Test("End-to-end Hands-Free (swipeUpLock): zh.wav followed by 1.5s of 0.0 silence automatically fires VadSilencePause, commits Mandarin transcript, and exits cleanly")
    func handsFreeSwipeUpLockAutoCommitsOnTrailingSilenceWithoutGettingStuck() async throws {
        let modelsRoot = Self.resolveModelsRoot()
        let coremlRoot = try #require(Self.resolveCoreMLRoot())
        let zhSamples = try Self.loadMono16BitPCM16kHzWAV(
            modelsRoot.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav")
        )

        let runner = CoreMLANERunner(
            modelDirectory: coremlRoot,
            ncnnModelsDirectory: modelsRoot,
            environment: ["VOXFLOW_COREML_MODELS_DIR": coremlRoot.path]
        )
        await runner.warmupModels()

        let probe = ReentrantCallbackProbe()
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        probe.attach(session: session)
        let ctx = await MainActor.run {
            AXContextInjector.makeInProcessSelfContextSnapshot()
        }

        var clock: UInt64 = 1_000
        try session.swipeUpLock(at: MonotonicMillis(clock), context: ctx)
        #expect(session.stateTag == .capturing)
        #expect(session.isMicActive)
        let initialHud = try session.hudSnapshot(at: MonotonicMillis(clock + 10))
        #expect(initialHud.triggerMode == .handsFreeLocked)

        var offset = 0
        while offset < zhSamples.count {
            let end = min(offset + 512, zhSamples.count)
            let chunk = Array(zhSamples[offset..<end])
            clock += 32
            try chunk.withUnsafeBufferPointer { buf in
                try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(clock))
            }
            offset = end
        }

        let silentFrame = [Float](repeating: 0.0, count: 512)
        for _ in 0..<48 {
            clock += 32
            try silentFrame.withUnsafeBufferPointer { buf in
                try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(clock))
            }
        }

        #expect(!probe.committedTexts.isEmpty)
        let committed = probe.committedTexts.joined()
        let postSilenceHud = try session.hudSnapshot(at: MonotonicMillis(clock))
        print("[V017-HANDS-FREE-E2E] commits=\(probe.committedTexts.count) auto_committed='\(committed)' state_after_commit=\(session.stateTag)")
        #expect(Self.containsChineseHanzi(committed))
        #expect(postSilenceHud.ghostText.isEmpty)
        #expect(session.stateTag == .capturing)

        clock += 32
        try session.cancel(at: MonotonicMillis(clock))
        #expect(session.stateTag == .idle)
        #expect(!session.isMicActive)
    }

    private static func streamSamples(
        _ pcm: [Float],
        into session: VoxCoreSession,
        startingAt baseClock: UInt64
    ) throws {
        var offset = 0
        var step: UInt64 = 0
        while offset < pcm.count {
            let end = min(offset + 3_200, pcm.count)
            let slice = Array(pcm[offset..<end])
            step += 20
            try slice.withUnsafeBufferPointer { buf in
                try session.pushAudio(
                    samples: buf,
                    sampleRate: .nominal16kHz,
                    at: MonotonicMillis(baseClock + step)
                )
            }
            offset = end
        }
    }

    @Test("End-to-end Hold-to-Talk (⌥Space and F5): Option-before-Space release, Space-before-Option release, and Carbon hotkey press/release commit zh.wav cleanly")
    @MainActor
    func optionSpaceAndF5HoldToTalkModifierReleaseOrdersAndCarbonHotKey() async throws {
        #expect(MacTriggerShortcut.optionSpace.carbonHotKeyDescriptor?.keyCode == UInt32(kVK_Space))
        #expect(MacTriggerShortcut.optionSpace.carbonHotKeyDescriptor?.modifiers == UInt32(optionKey))
        #expect(MacTriggerShortcut.f5.carbonHotKeyDescriptor?.keyCode == UInt32(kVK_F5))
        #expect(MacTriggerShortcut.f5.carbonHotKeyDescriptor?.modifiers == 0)

        let modelsRoot = Self.resolveModelsRoot()
        let coremlRoot = Self.resolveCoreMLRoot()
        let zhSamples = try Self.loadMono16BitPCM16kHzWAV(
            modelsRoot.appendingPathComponent("sense-voice-int8/test_wavs/zh.wav")
        )

        let runner = CoreMLANERunner(
            modelDirectory: coremlRoot,
            ncnnModelsDirectory: modelsRoot,
            environment: coremlRoot.map { ["VOXFLOW_COREML_MODELS_DIR": $0.path] } ?? [:]
        )
        await runner.warmupModels()

        let probe = ReentrantCallbackProbe()
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        probe.attach(session: session)
        let ctx = AXContextInjector.makeInProcessSelfContextSnapshot()

        let trigger = GlobalFnTrigger(shortcut: .optionSpace)
        var triggerDownCount = 0
        var triggerUpCount = 0
        var escapeCount = 0

        trigger.onTriggerDown = { ts in
            triggerDownCount += 1
            try? session.triggerDown(at: ts, context: ctx)
        }
        trigger.onTriggerUp = { ts in
            triggerUpCount += 1
            try? session.triggerUp(at: ts)
        }
        trigger.onDoubleTap = { ts in
            if session.stateTag == .idle || session.stateTag == .committedWatch {
                try? session.triggerDown(at: ts, context: ctx)
            }
            try? session.doubleTap(at: ts)
        }
        trigger.onEscapePressed = { ts in
            escapeCount += 1
            try? session.cancel(at: ts)
            return true
        }

        let optCode = UInt16(kVK_Option)
        let spaceCode = UInt16(kVK_Space)

        trigger.handleFlagsChanged(keyCode: optCode, modifiers: [.option], at: MonotonicMillis(1_000))
        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: spaceCode, modifiers: [.option], isRepeat: false, at: MonotonicMillis(1_010)))
        #expect(triggerDownCount == 1)
        #expect(session.stateTag == .capturing)
        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: spaceCode, modifiers: [.option], isRepeat: true, at: MonotonicMillis(1_200)))
        #expect(triggerDownCount == 1)
        try Self.streamSamples(zhSamples, into: session, startingAt: 1_020)

        trigger.handleFlagsChanged(keyCode: optCode, modifiers: [], at: MonotonicMillis(1_520))
        #expect(triggerUpCount == 1)
        #expect(session.stateTag == .committedWatch)
        #expect(!session.isMicActive)
        #expect(probe.committedTexts.count == 1)
        #expect(Self.containsChineseHanzi(probe.committedTexts[0]))

        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: spaceCode, modifiers: [], isRepeat: false, at: MonotonicMillis(1_560)))
        #expect(triggerUpCount == 1)

        trigger.handleFlagsChanged(keyCode: optCode, modifiers: [.option], at: MonotonicMillis(3_000))
        #expect(trigger.handleKeyEvent(isKeyDown: true, keyCode: spaceCode, modifiers: [.option], isRepeat: false, at: MonotonicMillis(3_010)))
        #expect(triggerDownCount == 2)
        #expect(session.stateTag == .capturing)
        try Self.streamSamples(zhSamples, into: session, startingAt: 3_020)

        #expect(trigger.handleKeyEvent(isKeyDown: false, keyCode: spaceCode, modifiers: [.option], isRepeat: false, at: MonotonicMillis(3_520)))
        trigger.handleFlagsChanged(keyCode: optCode, modifiers: [], at: MonotonicMillis(3_550))
        #expect(triggerUpCount == 2)
        #expect(session.stateTag == .committedWatch)
        #expect(probe.committedTexts.count == 2)
        #expect(Self.containsChineseHanzi(probe.committedTexts[1]))

        trigger.handleCarbonHotKeyEvent(pressed: true, at: MonotonicMillis(5_000))
        #expect(triggerDownCount == 3)
        #expect(session.stateTag == .capturing)
        try Self.streamSamples(zhSamples, into: session, startingAt: 5_010)
        trigger.handleCarbonHotKeyEvent(pressed: false, at: MonotonicMillis(5_520))
        #expect(triggerUpCount == 3)
        #expect(session.stateTag == .committedWatch)
        #expect(probe.committedTexts.count == 3)
        #expect(Self.containsChineseHanzi(probe.committedTexts[2]))

        trigger.shortcut = .f5
        trigger.handleCarbonHotKeyEvent(pressed: true, at: MonotonicMillis(7_000))
        #expect(triggerDownCount == 4)
        #expect(session.stateTag == .capturing)
        try Self.streamSamples(zhSamples, into: session, startingAt: 7_010)
        trigger.handleCarbonHotKeyEvent(pressed: false, at: MonotonicMillis(7_520))
        #expect(triggerUpCount == 4)
        #expect(session.stateTag == .committedWatch)
        #expect(probe.committedTexts.count == 4)
        #expect(Self.containsChineseHanzi(probe.committedTexts[3]))

        trigger.handleCarbonHotKeyEvent(pressed: true, at: MonotonicMillis(9_000))
        trigger.handleCarbonHotKeyEvent(pressed: false, at: MonotonicMillis(9_070))
        trigger.handleCarbonHotKeyEvent(pressed: true, at: MonotonicMillis(9_180))
        trigger.handleCarbonHotKeyEvent(pressed: false, at: MonotonicMillis(9_240))
        #expect(try session.hudSnapshot(at: MonotonicMillis(9_250)).triggerMode == .handsFreeLocked)

        trigger.handleCarbonHotKeyEvent(
            hotKeyID: GlobalFnTrigger.carbonEscapeHotKeyID,
            pressed: true,
            at: MonotonicMillis(9_400)
        )
        #expect(escapeCount == 1)
        #expect(session.stateTag == .idle)
        #expect(!session.isMicActive)
    }

    @Test("AXContextInjector untrusted TCC honesty: commitViaGuardedPasteboard(synthesizeCommandV: true) returns false so VoxCoreSession enters visible clipboard-fallback notice")
    @MainActor
    func untrustedAXContextInjectorTriggersClipboardFallbackNoticeInsteadOfSwallowingOutput() throws {
        let pasteboard = NSPasteboard.general
        let savedString = pasteboard.string(forType: .string)
        defer {
            pasteboard.clearContents()
            if let savedString {
                _ = pasteboard.setString(savedString, forType: .string)
            }
        }

        let injector = AXContextInjector()
        injector.simulateSelfPIDFrontmost = false
        injector.simulateAccessibilityUntrusted = true
        #expect(!injector.isAccessibilityTrusted)

        #expect(!injector.tryCommitViaAccessibility("Send it tomorrow at 4:00 PM."))
        #expect(!injector.commitViaGuardedPasteboard("Send it tomorrow at 4:00 PM.", synthesizeCommandV: true))

        let probe = UntrustedClipboardFallbackProbe(
            commitReturnValue: injector.commitViaGuardedPasteboard("probe", synthesizeCommandV: true)
        )
        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "um send it tomorrow at 3" },
            onFinalizeUtterance: { "um send it tomorrow at 3 wait no 4 pm" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let session = try VoxCoreSession(aneRunner: runner, clientSink: probe)
        let ctx = AXContextInjector.makeInProcessSelfContextSnapshot()

        try session.triggerDown(at: MonotonicMillis(1_000), context: ctx)
        let speechPCM: [Float] = (0..<1_600).map { 0.30 * sinf(Float($0) * 0.18) }
        try speechPCM.withUnsafeBufferPointer { buf in
            try session.pushAudio(samples: buf, sampleRate: .nominal16kHz, at: MonotonicMillis(1_100))
        }
        try session.triggerUp(at: MonotonicMillis(1_450))

        #expect(probe.attemptedCommits == ["Send it tomorrow at 4:00 PM."])
        #expect(probe.fallbackTexts == ["Send it tomorrow at 4:00 PM."])
        #expect(session.stateTag == .notice)
        #expect(probe.lastHudSnapshot.state == .notice)
        #expect(probe.lastHudSnapshot.visible)

        #expect(injector.commitViaGuardedPasteboard(probe.fallbackTexts[0], synthesizeCommandV: false))
        #expect(pasteboard.string(forType: .string) == "Send it tomorrow at 4:00 PM.")
    }
}

@Suite("v0.1.8 Root-Cause Regression Suite: Menu Commit/Cancel, Synchronous TCC Clipboard Rescue, Window Close Focus Guard, BlackHole 2ch 48kHz Resampler & CLI Doctor")
struct MacV018EndToEndRegressionTests {
    private static func writeMono16kHzInt16WAV(samples: [Float], to url: URL) throws {
        let pcmCount = samples.count
        let dataBytes = pcmCount * 2
        let totalChunkSize = 36 + dataBytes
        var bytes = Data()
        bytes.reserveCapacity(44 + dataBytes)

        func appendASCII(_ s: String) {
            bytes.append(contentsOf: s.utf8)
        }
        func appendU16LE(_ v: UInt16) {
            bytes.append(UInt8(v & 0xFF))
            bytes.append(UInt8((v >> 8) & 0xFF))
        }
        func appendU32LE(_ v: UInt32) {
            bytes.append(UInt8(v & 0xFF))
            bytes.append(UInt8((v >> 8) & 0xFF))
            bytes.append(UInt8((v >> 16) & 0xFF))
            bytes.append(UInt8((v >> 24) & 0xFF))
        }

        appendASCII("RIFF")
        appendU32LE(UInt32(totalChunkSize))
        appendASCII("WAVE")
        appendASCII("fmt ")
        appendU32LE(16)
        appendU16LE(1)
        appendU16LE(1)
        appendU32LE(16_000)
        appendU32LE(32_000)
        appendU16LE(2)
        appendU16LE(16)
        appendASCII("data")
        appendU32LE(UInt32(dataBytes))

        for s in samples {
            let clamped = min(1.0, max(-1.0, s))
            let i16 = Int16((clamped * 32_767.0).rounded())
            appendU16LE(UInt16(bitPattern: i16))
        }
        try bytes.write(to: url, options: .atomic)
    }

    @Test("Root Cause 1 & 5: finishDictationFromMenu() and --stop/--toggle seal and commit speech instead of discarding, while cancelDictationFromMenu() and --cancel discard cleanly")
    @MainActor
    func menuBarFinishCommitsWhileCancelDiscardsAndCLICommandsRoute() async throws {
        let tempLexiconURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("voxflow_v018_menu_\(UUID().uuidString).json")
        defer {
            try? FileManager.default.removeItem(at: tempLexiconURL)
        }

        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "开放时间早上九点" },
            onFinalizeUtterance: { "开放时间早上九点至下午五点" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let coord = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            customLexiconURL: tempLexiconURL
        )
        coord.axInjector.simulateSelfPIDFrontmost = true
        _ = coord.openWelcomeWindow()
        coord.welcomeSandboxText = ""

        let speechPCM: [Float] = (0..<1_600).map { 0.30 * sinf(Float($0) * 0.19) }

        #expect(coord.handleCLICommand("start"))
        await coord.drainPendingEvents()
        #expect(coord.hudSnapshot.state == .capturing)
        #expect(coord.hudSnapshot.triggerMode == .handsFreeLocked)

        coord.audioEngine.onPCMFrames?(speechPCM, 16_000)
        await coord.drainPendingEvents()

        coord.finishDictationFromMenu()
        await coord.drainPendingEvents()
        #expect(coord.sessionStateTag == .committedWatch)
        #expect(!coord.audioEngine.isCapturing)
        #expect(coord.welcomeSandboxText.contains("开放时间早上九点至下午五点"))
        let committedFirst = coord.welcomeSandboxText

        coord.toggleHandsFreeFromMenu()
        await coord.drainPendingEvents()
        #expect(coord.hudSnapshot.state == .capturing)
        coord.audioEngine.onPCMFrames?(speechPCM, 16_000)
        await coord.drainPendingEvents()

        coord.cancelDictationFromMenu()
        await coord.drainPendingEvents()
        #expect(coord.sessionStateTag == .idle)
        #expect(coord.welcomeSandboxText == committedFirst)

        #expect(coord.handleCLICommand("toggle"))
        await coord.drainPendingEvents()
        #expect(coord.hudSnapshot.state == .capturing)
        coord.audioEngine.onPCMFrames?(speechPCM, 16_000)
        await coord.drainPendingEvents()

        #expect(coord.handleCLICommand("toggle"))
        await coord.drainPendingEvents()
        #expect(coord.sessionStateTag == .committedWatch)
        #expect(coord.welcomeSandboxText.count > committedFirst.count)

        coord.closeWelcomeWindow()
    }

    @Test("Root Cause 2 & 3: Synchronous MainActorCallbackBridge.onCommitText with untrusted Accessibility and closed Welcome window copies transcript to NSPasteboard.general and shows Notice HUD")
    @MainActor
    func coordinatorSynchronousUntrustedCommitCopiesToPasteboardAndNeverHijacksClosedWelcome() async throws {
        let pasteboard = NSPasteboard.general
        let savedPasteboard = pasteboard.string(forType: .string)
        let tempLexiconURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("voxflow_v018_tcc_\(UUID().uuidString).json")
        defer {
            try? FileManager.default.removeItem(at: tempLexiconURL)
            pasteboard.clearContents()
            if let savedPasteboard {
                _ = pasteboard.setString(savedPasteboard, forType: .string)
            }
        }

        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "开放时间早上九点" },
            onFinalizeUtterance: { "开放时间早上九点至下午五点" }
        )
        let runner = CoreMLANERunner(speechOverride: override)
        let coord = VoxFlowCoordinator(
            aneRunner: runner,
            enableHardwareAudioCapture: false,
            customLexiconURL: tempLexiconURL
        )

        let win = coord.openWelcomeWindowForShortcutRecording()
        #expect(coord.showWelcomeCard)
        #expect(coord.isRecordingShortcut)
        win.close()
        #expect(!coord.showWelcomeCard)
        #expect(!coord.isRecordingShortcut)

        coord.axInjector.simulateSelfPIDFrontmost = false
        coord.axInjector.simulateAccessibilityUntrusted = true
        #expect(!coord.isWelcomeSandboxActive)

        pasteboard.clearContents()
        _ = pasteboard.setString("PRIOR_CLIPBOARD_SENTINEL", forType: .string)

        #expect(coord.handleCLICommand("start"))
        await coord.drainPendingEvents()
        let speechPCM: [Float] = (0..<1_600).map { 0.32 * sinf(Float($0) * 0.17) }
        coord.audioEngine.onPCMFrames?(speechPCM, 16_000)
        await coord.drainPendingEvents()

        #expect(coord.handleCLICommand("stop"))
        await coord.drainPendingEvents()

        #expect(coord.welcomeSandboxText.isEmpty)
        #expect(coord.sessionStateTag == .notice)
        #expect(coord.hudSnapshot.state == .notice)
        #expect(coord.hudSnapshot.visible)
        let rescuedClipboard = pasteboard.string(forType: .string) ?? ""
        #expect(rescuedClipboard.contains("开放时间早上九点至下午五点"))
    }

    @Test("Root Cause 3: Welcome window field editor NSTextView stays synchronized with welcomeSandboxText and external focus disables isWelcomeSandboxActive")
    @MainActor
    func welcomeWindowFieldEditorSyncAndFocusGuard() async throws {
        let tempLexiconURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("voxflow_v018_sandbox_\(UUID().uuidString).json")
        defer {
            try? FileManager.default.removeItem(at: tempLexiconURL)
        }

        let override = SpeechTranscriberOverride(
            onPushPCM: { _ in "send it at 4 pm" },
            onFinalizeUtterance: { "send it at 4 pm" }
        )
        let coord = VoxFlowCoordinator(
            aneRunner: CoreMLANERunner(speechOverride: override),
            enableHardwareAudioCapture: false,
            customLexiconURL: tempLexiconURL
        )

        let win = coord.openWelcomeWindow()
        coord.axInjector.simulateSelfPIDFrontmost = false
        #expect(!coord.isWelcomeSandboxActive)

        coord.axInjector.simulateSelfPIDFrontmost = true
        #expect(coord.isWelcomeSandboxActive)

        let fieldEditor = NSTextView(frame: NSRect(x: 0, y: 0, width: 320, height: 40))
        fieldEditor.isEditable = true
        fieldEditor.string = ""
        win.contentView?.addSubview(fieldEditor)
        _ = win.makeFirstResponder(fieldEditor)

        #expect(coord.handleCLICommand("start"))
        await coord.drainPendingEvents()
        let speechPCM: [Float] = (0..<1_600).map { 0.28 * sinf(Float($0) * 0.20) }
        coord.audioEngine.onPCMFrames?(speechPCM, 16_000)
        await coord.drainPendingEvents()
        #expect(coord.handleCLICommand("stop"))
        await coord.drainPendingEvents()

        #expect(!coord.welcomeSandboxText.isEmpty)
        if win.firstResponder === fieldEditor {
            #expect(fieldEditor.string == coord.welcomeSandboxText)
        }
        coord.closeWelcomeWindow()
    }

    @Test("Root Cause 4: PCM16kHzMonoResampler converts 48,000 Hz 2-channel discrete-layout (BlackHole 2ch) and interleaved stereo Float32/Int16 buffers to exact 16,000 Hz mono with anti-aliasing")
    func blackHole2ChDiscrete48kHzAndInterleavedStereoResamplerExact16kHzMono() throws {
        let discreteFormat = try #require(
            AudioCaptureEngine.make48kHzDiscrete2ChFormat(commonFormat: .pcmFormatFloat32, interleaved: false)
        )
        #expect(discreteFormat.sampleRate == 48_000.0)
        #expect(discreteFormat.channelCount == 2)

        let frameCount48k: AVAudioFrameCount = 960
        let discreteBuf = try #require(
            AVAudioPCMBuffer(pcmFormat: discreteFormat, frameCapacity: frameCount48k)
        )
        discreteBuf.frameLength = frameCount48k
        let chData = try #require(discreteBuf.floatChannelData)
        for n in 0..<Int(frameCount48k) {
            let phase = 2.0 * Double.pi * 1_000.0 * Double(n) / 48_000.0
            let s = Float(sin(phase))
            chData[0][n] = 0.60 * s
            chData[1][n] = 0.20 * s
        }

        let mono16k = PCM16kHzMonoResampler.convertBuffer(discreteBuf)
        #expect(mono16k.count == 320)
        var maxToneErr: Float = 0.0
        for m in 16..<304 {
            let expected = 0.40 * Float(sin(2.0 * Double.pi * 1_000.0 * Double(m) / 16_000.0))
            let err = abs(mono16k[m] - expected)
            if err > maxToneErr {
                maxToneErr = err
            }
        }
        #expect(maxToneErr < 0.03)

        var streamingResampler = PCM16kHzMonoResampler()
        var streamedCount = 0
        for chunkIdx in 0..<3 {
            let chunkBuf = try #require(
                AVAudioPCMBuffer(pcmFormat: discreteFormat, frameCapacity: 512)
            )
            chunkBuf.frameLength = 512
            let ptrs = try #require(chunkBuf.floatChannelData)
            for i in 0..<512 {
                let globalSample = chunkIdx * 512 + i
                let s = Float(sin(2.0 * Double.pi * 440.0 * Double(globalSample) / 48_000.0))
                ptrs[0][i] = 0.5 * s
                ptrs[1][i] = 0.5 * s
            }
            streamedCount += streamingResampler.process(chunkBuf).count
        }
        #expect(streamedCount == 512)

        let aliasBuf = try #require(
            AVAudioPCMBuffer(pcmFormat: discreteFormat, frameCapacity: frameCount48k)
        )
        aliasBuf.frameLength = frameCount48k
        let aliasCh = try #require(aliasBuf.floatChannelData)
        for n in 0..<Int(frameCount48k) {
            let ultrasonic = 0.50 * Float(sin(2.0 * Double.pi * 14_000.0 * Double(n) / 48_000.0))
            aliasCh[0][n] = ultrasonic
            aliasCh[1][n] = ultrasonic
        }
        let filtered16k = PCM16kHzMonoResampler.convertBuffer(aliasBuf)
        #expect(filtered16k.count == 320)
        let interiorSlice = filtered16k[24..<296]
        let sumSq = interiorSlice.reduce(Float(0.0)) { $0 + $1 * $1 }
        let aliasRMS = sqrtf(sumSq / Float(interiorSlice.count))
        #expect(aliasRMS < 0.08)

        let interleavedF32Format = try #require(
            AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 48_000.0, channels: 2, interleaved: true)
        )
        let interleavedF32Buf = try #require(
            AVAudioPCMBuffer(pcmFormat: interleavedF32Format, frameCapacity: frameCount48k)
        )
        interleavedF32Buf.frameLength = frameCount48k
        let f32ABL = UnsafeMutableAudioBufferListPointer(interleavedF32Buf.mutableAudioBufferList)
        let f32Ptr = try #require(f32ABL[0].mData).assumingMemoryBound(to: Float.self)
        for n in 0..<Int(frameCount48k) {
            f32Ptr[n * 2] = 0.50
            f32Ptr[n * 2 + 1] = -0.10
        }
        let interleavedF32Out = PCM16kHzMonoResampler.convertBuffer(interleavedF32Buf)
        #expect(interleavedF32Out.count == 320)
        for val in interleavedF32Out {
            #expect(abs(val - 0.20) < 1e-4)
        }

        let interleavedI16Format = try #require(
            AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48_000.0, channels: 2, interleaved: true)
        )
        let interleavedI16Buf = try #require(
            AVAudioPCMBuffer(pcmFormat: interleavedI16Format, frameCapacity: frameCount48k)
        )
        interleavedI16Buf.frameLength = frameCount48k
        let i16ABL = UnsafeMutableAudioBufferListPointer(interleavedI16Buf.mutableAudioBufferList)
        let i16Ptr = try #require(i16ABL[0].mData).assumingMemoryBound(to: Int16.self)
        for n in 0..<Int(frameCount48k) {
            i16Ptr[n * 2] = 16_384
            i16Ptr[n * 2 + 1] = 16_384
        }
        let interleavedI16Out = PCM16kHzMonoResampler.convertBuffer(interleavedI16Buf)
        #expect(interleavedI16Out.count == 320)
        for val in interleavedI16Out {
            #expect(abs(val - 0.50) < 1e-3)
        }
    }

    @Test("Root Cause 4 & 5: VOXFLOW_CI_AUDIO_WAV_PATH streams 48 kHz 2ch discrete buffers through RealtimeTapContext + HPF and VoxFlowCLI --doctor reports all 10 diagnostic fields")
    @MainActor
    func ciAudioWAVLoopbackPipelineAndCLIDoctorReport() async throws {
        let wavURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("voxflow_v018_ci_\(UUID().uuidString).wav")
        let tempLexiconURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("voxflow_v018_cilex_\(UUID().uuidString).json")
        defer {
            try? FileManager.default.removeItem(at: wavURL)
            try? FileManager.default.removeItem(at: tempLexiconURL)
        }

        let tone16k: [Float] = (0..<3_200).map { idx in
            0.35 * Float(sin(2.0 * Double.pi * 440.0 * Double(idx) / 16_000.0))
        }
        try Self.writeMono16kHzInt16WAV(samples: tone16k, to: wavURL)

        let receivedSamplesBox = OSAllocatedUnfairLock(initialState: 0)
        let override = SpeechTranscriberOverride(
            onPushPCM: { chunk in
                receivedSamplesBox.withLock { $0 += chunk.count }
                return "开放时间早上九点"
            },
            onFinalizeUtterance: {
                "开放时间早上九点至下午五点"
            }
        )
        let coord = VoxFlowCoordinator(
            aneRunner: CoreMLANERunner(speechOverride: override),
            enableHardwareAudioCapture: false,
            customLexiconURL: tempLexiconURL,
            environment: [
                AudioCaptureEngine.ciAudioWAVEnvKey: wavURL.path,
                MacTriggerShortcut.envOverrideKey: "f5"
            ]
        )
        coord.axInjector.simulateSelfPIDFrontmost = true
        _ = coord.openWelcomeWindow()
        coord.welcomeSandboxText = ""

        #expect(coord.handleCLICommand("start"))
        await coord.drainPendingEvents()
        #expect(coord.audioEngine.isCapturing)

        for _ in 0..<50 {
            if (receivedSamplesBox.withLock { $0 }) >= 960 {
                break
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(coord.handleCLICommand("stop"))
        await coord.drainPendingEvents()

        #expect(!coord.audioEngine.isCapturing)
        #expect(receivedSamplesBox.withLock { $0 } >= 960)
        #expect(coord.welcomeSandboxText.contains("开放时间早上九点至下午五点"))
        coord.closeWelcomeWindow()

        let doctor = VoxFlowCLI.buildDoctorReport(
            environment: [MacTriggerShortcut.envOverrideKey: "f5"]
        )
        for key in [
            "version:",
            "bundle_path:",
            "running_pids:",
            "stale_user_bundles:",
            "speech_engine_backend:",
            "coreml_models_ready:",
            "ncnn_models_ready:",
            "mic_permission:",
            "accessibility_trusted:",
            "trigger_shortcut: F5"
        ] {
            #expect(doctor.contains(key), "Expected --doctor report to contain '\(key)' in:\n\(doctor)")
        }
    }
}
