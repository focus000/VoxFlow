import AppKit
import CoreML
import CoreMLANEBridge
import Foundation
import RustCoreBridge
import Testing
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
