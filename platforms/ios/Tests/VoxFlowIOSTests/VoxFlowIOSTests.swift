import Foundation
import Testing
@testable import VoxFlowApp
@testable import VoxFlowKeyboardExtension
@testable import VoxFlowSharedIPC

struct VoxFlowIOSArchitectureTests {
    @Test(arguments: ["iPhone15,2", "iPhone15,3", "iPhone16,1", "iPhone16,2"])
    func `A16 Bionic devices trigger FluidAudio 828 FP16 LUT6 encoder fallback`(machine: String) {
        let profile = HardwareErrataDetector.probe(
            machineIdentifier: machine,
            physicalMemoryBytes: 6 * 1024 * 1024 * 1024
        )
        #expect(profile.requiresA16Fp16EncoderFallback)
        #expect(profile.encoderQuantization == .fp16OrPalettizedLUT6)
        #expect(profile.streamingEncoderModelName.contains("FP16-LUT6"))
        #expect(profile.finalEncoderModelName.contains("FP16-LUT6"))
    }

    @Test(arguments: ["iPhone15,4", "iPhone15,5", "iPhone17,1", "iPhone17,2", "iPhone18,1"])
    func `A17 Pro and newer devices select INT8 sparse palette encoders`(machine: String) {
        let profile = HardwareErrataDetector.probe(
            machineIdentifier: machine,
            physicalMemoryBytes: 8 * 1024 * 1024 * 1024
        )
        #expect(!profile.requiresA16Fp16EncoderFallback)
        #expect(profile.encoderQuantization == .int8OrSparsePalette)
        #expect(profile.polishPolicy == .tier1To3MultifunctionSLM)
    }

    @Test(arguments: [320.0, 339.0, 375.0, 393.0, 430.0])
    func `keyboard key grid maintains 0.0pt vertical shift and 320pt compact mode`(width: Double) {
        let geo = KeyboardGeometry(containerWidthPt: width, isLandscape: false)
        #expect(geo.voiceBarHeightPt == 44.0)
        #expect(geo.keyGridOriginYPt == 44.0)
        if width < 340.0 {
            #expect(geo.layoutDensity == .compact320)
        } else {
            #expect(geo.layoutDensity == .standard)
        }
    }

    @Test
    func `VoiceBarReducer enforces 220ms hysteresis, 28pt rubber-band lock, and two-stage undo`() {
        let (s1, fx1) = VoiceBarReducer.step(
            state: .idle,
            event: .pillTouchDown(now: Millis(rawValue: 1_000), isAppWarm: true)
        )
        #expect(fx1.contains(.fireTouchDownHaptic))

        let (sTap, _) = VoiceBarReducer.step(
            state: s1,
            event: .pillTouchUp(now: Millis(rawValue: 1_140))
        )
        #expect(sTap == .toggleToTalkCapturing(latchedAt: Millis(rawValue: 1_140)))

        let (sHold, _) = VoiceBarReducer.step(
            state: s1,
            event: .pillTouchUp(now: Millis(rawValue: 1_260))
        )
        #expect(sHold == .polishing(sessionId: .none))

        let (sDragPartial, _) = VoiceBarReducer.step(
            state: s1,
            event: .pillDragVertical(deltaUpPt: 18.0)
        )
        if case let .pressingHysteresis(_, drag, rubber) = sDragPartial {
            #expect(drag == 18.0)
            #expect(rubber > 0.0 && rubber < 18.0)
        } else {
            Issue.record("Expected pressingHysteresis during sub-threshold drag")
        }

        let (sLocked, fxLock) = VoiceBarReducer.step(
            state: sDragPartial,
            event: .pillDragVertical(deltaUpPt: 28.5)
        )
        #expect(sLocked == .handsFreeLocked(lockedAt: Millis(rawValue: 1_000)))
        #expect(fxLock.contains(.sendIpcCommand(.swipeUpLock, now: Millis(rawValue: 1_000))))

        let (sCommitted, _) = VoiceBarReducer.step(
            state: sHold,
            event: .ipcTranscriptArrived(
                phase: .committedWatch,
                sessionId: IpcSessionId(rawValue: 7),
                polishedCommit: "Send it tomorrow at 4:00 PM.",
                rawTranscript: "uh send it tomorrow at 3 wait no 4pm",
                undoStage: .polishedActive,
                notice: .none,
                isNewCommit: true,
                now: Millis(rawValue: 1_400)
            )
        )

        let (sUndo1, fxUndo1) = VoiceBarReducer.step(
            state: sCommitted,
            event: .undoChipTapped(now: Millis(rawValue: 2_000))
        )
        #expect(
            fxUndo1.contains(
                .replaceDocumentText(
                    oldText: "Send it tomorrow at 4:00 PM.",
                    newText: "uh send it tomorrow at 3 wait no 4pm"
                )
            )
        )

        let (sUndo2, fxUndo2) = VoiceBarReducer.step(
            state: sUndo1,
            event: .undoChipTapped(now: Millis(rawValue: 2_400))
        )
        #expect(sUndo2 == .idle)
        #expect(
            fxUndo2.contains(
                .replaceDocumentText(
                    oldText: "uh send it tomorrow at 3 wait no 4pm",
                    newText: ""
                )
            )
        )
    }

    @Test
    func `momentum swipe-to-delete uses 0.11 pt per ms velocity and 0.998 decay projection`() {
        #expect(FluidPhysics.shouldCommitSwipeToDelete(translationX: -24.0, velocityXPtPerMs: -0.18))
        #expect(!FluidPhysics.shouldCommitSwipeToDelete(translationX: -18.0, velocityXPtPerMs: -0.02))
        let rubber = FluidPhysics.rubberband(delta: 40.0, dimension: 44.0, constant: 0.55)
        #expect(rubber > 14.0 && rubber < 24.0)
    }

    @Test
    func `SurroundingEditWatcher learns 15s post-commit user edits and suppresses secure fields`() {
        var watcher = SurroundingEditWatcher()
        watcher.arm(
            beforeInputPriorToCommit: "Hello ",
            committedText: "please check Vox Flow docs",
            isSecureField: false,
            now: Millis(rawValue: 10_000)
        )
        let learned = watcher.observeContextChange(
            currentBeforeInput: "Hello please check VoxFlow docs",
            isSecureField: false,
            now: Millis(rawValue: 14_000)
        )
        #expect(learned?.original == "Vox Flow")
        #expect(learned?.corrected == "VoxFlow")

        watcher.arm(
            beforeInputPriorToCommit: "",
            committedText: "secret passphrase",
            isSecureField: true,
            now: Millis(rawValue: 20_000)
        )
        let blocked = watcher.observeContextChange(
            currentBeforeInput: "edited passphrase",
            isSecureField: true,
            now: Millis(rawValue: 21_000)
        )
        #expect(blocked == nil)
    }

    @Test
    func `PromptLookupSpeculativeDrafter proposes K=8 continuation tokens and BC1S aligns to 32 FP16`() {
        let tokens: [Int32] = [11, 22, 33, 44, 55, 66, 77, 88, 99, 110, 121, 132]
        let drafter = PromptLookupSpeculativeDrafter(transcriptTokens: tokens)
        let draft = drafter.proposeDraft(contextSuffix: [11, 22, 33][...])
        #expect(draft == [44, 55, 66, 77, 88, 99, 110, 121])

        let accepted = PromptLookupSpeculativeDrafter.acceptVerifiedPrefix(
            draftTokens: [44, 55, 66, 77],
            aneArgmaxTokens: [44, 55, 999, 77, 88]
        )
        #expect(accepted == [44, 55, 999])

        let bc1s = BC1STensorLayout(channels: 512, sequenceLength: 70)
        #expect(bc1s.shape4D == [1, 512, 1, 96])
    }

    @Test
    func `VoxFlowSharedRing round-trips 256 KB mmap SeqLock UTF-8 and waveform frames`() throws {
        let shmURL = FileManager.default.temporaryDirectory
            .appending(path: "voxflow_swift_test_\(UUID().uuidString).shm")
        defer { try? FileManager.default.removeItem(at: shmURL) }

        let writer = try VoxFlowSharedRing(shmURL: shmURL, createIfMissing: true)
        let reader = try VoxFlowSharedRing(shmURL: shmURL, createIfMissing: false)

        let multilingual = "Đặng Thị Hồng Nhung 说：请检查 🚀 CoreML ANE!"
        writer.publishTranscript(
            sessionId: IpcSessionId(rawValue: 42),
            isNewPartial: true,
            isNewCommit: true,
            phase: .committedWatch,
            triggerMode: .pushToTalk,
            signalTag: 4,
            contextProfile: .codeIde,
            undoStage: .polishedActive,
            replaceSelection: false,
            secureLock: false,
            badgeLabel: "Code",
            elapsedLabel: "0:03",
            partialText: multilingual,
            rawTranscript: "raw " + multilingual,
            polishedCommitText: multilingual,
            notifyDarwin: false
        )

        let readResult = try reader.readTranscript(maxRetries: 128)
        guard case let .value(tx) = readResult else {
            Issue.record("Expected clean SeqLock transcript value")
            return
        }
        let verifiedText = try #require(Optional(tx.polishedCommitText))
        #expect(verifiedText == multilingual)
        #expect(tx.sessionId == IpcSessionId(rawValue: 42))
    }

    @Test
    func `UserLexiconItem serializes exact Rust LexiconEntry JSON array for FFI hotwords`() throws {
        let items = [
            UserLexiconItem(spokenForm: "Vox Flow", preferredForm: "VoxFlow", learnedCount: 2),
            UserLexiconItem(spokenForm: "西加加", preferredForm: "C++", learnedCount: 1)
        ]
        let json = try #require(UserLexiconItem.encodeFFIHotwordsJSON(items))
        let decoded = try JSONDecoder().decode([FFILexiconEntryPayload].self, from: Data(json.utf8))
        #expect(decoded.count == 2)
        #expect(decoded[0].canonical == "VoxFlow")
        #expect(decoded[0].aliases == ["Vox Flow"])
        #expect(decoded[0].observationCount == 2)
        #expect(decoded[0].source == "ImplicitAutoLearned")
        #expect(decoded[1].canonical == "C++")
        #expect(decoded[1].aliases == ["西加加"])
    }

    @Test
    func `VoxFlowAppGroup Info plist override falls back cleanly when unset or unexpanded`() {
        #expect(VoxFlowSharedRing.resolveAppGroupIdentifier(infoValue: nil) == "group.com.voxflow.shared")
        #expect(VoxFlowSharedRing.resolveAppGroupIdentifier(infoValue: "   ") == "group.com.voxflow.shared")
        #expect(VoxFlowSharedRing.resolveAppGroupIdentifier(infoValue: "$(VOXFLOW_APP_GROUP)") == "group.com.voxflow.shared")
        #expect(VoxFlowSharedRing.resolveAppGroupIdentifier(infoValue: "group.com.alice.voxflow") == "group.com.alice.voxflow")
    }
}
