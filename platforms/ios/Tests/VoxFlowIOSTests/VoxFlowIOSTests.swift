import CommonCrypto
import CryptoKit
import Foundation
import Testing
import VoxFlowFFI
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

    @Test
    @MainActor
    func `AnkerBeanBluetoothManager enforces lazy BLE init, pairs D3200 04.88, publishes VF_IOS_FLAG_BEAN_CONNECTED, and streams encrypted Opus button dictation over ipc shm`() throws {
        let tempRoot = FileManager.default.temporaryDirectory
            .appending(path: "voxflow_ios_bean_\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: tempRoot, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let shmURL = tempRoot.appending(path: "ipc.shm", directoryHint: .notDirectory)
        let beanDir = tempRoot.appending(path: "bean_store", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: beanDir, withIntermediateDirectories: true)

        let store = VoxFlowAppStore(
            customShmURL: shmURL,
            customBeanStorageURL: beanDir,
            enableHardwareBluetooth: false
        )
        let kbReader = try VoxFlowSharedRing(shmURL: shmURL, createIfMissing: false)

        #expect(!store.beanManager.isCentralManagerInitialized)
        #expect(!store.beanManager.hasPersistedBeanPairing)
        #expect(store.beanStatus.phase == .unpaired)

        store.pairAnkerBean(now: Millis(rawValue: 1_000))
        #expect(store.beanStatus.phase == .scanning)
        #expect(store.beanManager.pollTransportCommand() == .startScan)

        let d3200Mfr = Data([0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00])
        let initialUUID = "AF8C19E3-87CF-0C9B-BC19-D6E8DF3E79C3"
        store.beanManager.deliverDiscovery(
            peripheralId: initialUUID,
            localName: "soundcore Work",
            rssi: -34,
            serviceMatched: true,
            manufacturerData: d3200Mfr,
            now: Millis(rawValue: 1_100)
        )
        store.stepAnkerBeanSession(now: Millis(rawValue: 1_450))
        #expect(store.beanStatus.phase == .connecting)
        #expect(store.beanManager.pollTransportCommand() == .stopScan)
        #expect(
            store.beanManager.pollTransportCommand()
                == .connect(
                    targetMac: [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F],
                    peripheralHint: initialUUID
                )
        )

        store.beanManager.deliverConnected(
            peripheralId: initialUUID,
            maxWriteLen: 247,
            now: Millis(rawValue: 1_550)
        )
        let getInfoWrite = try #require(IOSBeanSimCrypto.popNextWrite(from: store.beanManager))
        #expect(getInfoWrite.count >= 10)
        #expect(getInfoWrite[5] == 0x01 && getInfoWrite[6] == 0x01)

        store.beanManager.deliverGattNotify(
            IOSBeanSimCrypto.decodeHex(IOSBeanSimCrypto.real0488InfoIdleHex),
            now: Millis(rawValue: 1_600)
        )
        let ecdhWrite = try #require(IOSBeanSimCrypto.popNextWrite(from: store.beanManager))
        #expect(ecdhWrite[5] == 0x2E && ecdhWrite[6] == 0x01)
        let hostPubKey = Data(ecdhWrite[9..<74])
        let ecdhReply = try IOSBeanSimCrypto.makeDeviceEcdhReply(hostUncompressedPubKey: hostPubKey)

        store.beanManager.deliverGattNotify(
            IOSBeanSimCrypto.buildRxFrame(status: 0x01, cmdType: 0x2E, cmdId: 0x01, payload: ecdhReply.payload),
            now: Millis(rawValue: 1_650)
        )
        let fileListWrite = try #require(IOSBeanSimCrypto.popNextWrite(from: store.beanManager))
        #expect(fileListWrite[5] == 0x1B && fileListWrite[6] == 0x0E)

        store.beanManager.deliverGattNotify(
            IOSBeanSimCrypto.decodeHex(IOSBeanSimCrypto.real0488FileList92BHex),
            now: Millis(rawValue: 1_700)
        )
        store.stepAnkerBeanSession(now: Millis(rawValue: 1_720))

        #expect(store.beanStatus.phase == .readyIdle)
        #expect(store.beanStatus.beanBatteryPct == 100)
        #expect(store.beanStatus.caseBatteryPct == 80)
        #expect(store.beanStatus.firmware == "04.88")
        #expect(store.beanStatus.pairedMac == "00:7F:1D:3E:9F:4F")
        #expect(store.beanManager.hasPersistedBeanPairing)
        #expect(kbReader.isContainingAppWarm())

        var rawVerifyRegion = VfIosShmRegion()
        let openRc = shmURL.path(percentEncoded: false).withCString { cPath in
            vf_ios_shm_open(&rawVerifyRegion, cPath, false)
        }
        #expect(openRc == VF_IOS_SHM_OK.rawValue)
        defer { vf_ios_shm_close(&rawVerifyRegion) }
        let publishedFlags = rawVerifyRegion.layout.pointee.header.status_flags
        #expect((publishedFlags & VF_IOS_FLAG_APP_WARM.rawValue) != 0)
        #expect((publishedFlags & VF_IOS_FLAG_ANE_READY.rawValue) != 0)
        #expect((publishedFlags & VF_IOS_FLAG_BEAN_CONNECTED.rawValue) != 0)

        let fileId: UInt32 = 1_736_099_900
        var fileIdLE = fileId.littleEndian
        let startPayload = withUnsafeBytes(of: &fileIdLE) { Data($0) }
        store.beanManager.deliverGattNotify(
            IOSBeanSimCrypto.buildRxFrame(status: 0x01, cmdType: 0x1A, cmdId: 0x06, payload: startPayload),
            now: Millis(rawValue: 2_000)
        )
        _ = IOSBeanSimCrypto.popNextWrite(from: store.beanManager)
        store.stepAnkerBeanSession(now: Millis(rawValue: 2_005))
        if case .capturing = store.engineState {
        } else {
            Issue.record("Expected VoxFlowAppStore to latch capturing state on physical Bean button press")
        }

        let fileKey = Data(repeating: 0x33, count: 32)
        let fileNonce = Data(repeating: 0x77, count: 16)
        store.beanManager.deliverGattNotify(
            IOSBeanSimCrypto.buildEncryptedFileHeadRx(
                fileId: fileId,
                sessionKey: ecdhReply.sessionKey,
                fileKey: fileKey,
                fileNonce: fileNonce
            ),
            now: Millis(rawValue: 2_030)
        )
        let opus160 = IOSBeanSimCrypto.decodeHex(IOSBeanSimCrypto.real0488OpusFrameHex)
        for seq: UInt32 in 0..<3 {
            store.beanManager.deliverGattNotify(
                IOSBeanSimCrypto.buildEncryptedAudioSliceRx(
                    sequence: seq,
                    flags: 0,
                    fileKey: fileKey,
                    fileNonce: fileNonce,
                    opusFrame160: opus160
                ),
                now: Millis(rawValue: 2_050 + UInt64(seq) * 20)
            )
        }
        store.stepAnkerBeanSession(now: Millis(rawValue: 2_120))
        #expect(store.beanStatus.phase == .streamingLive)
        #expect(store.beanStatus.beanCapturingAudio)

        let waveRead = try kbReader.readWaveform(maxRetries: 32)
        if case let .value(wave) = waveRead {
            #expect(wave.frameSeq > 0)
        } else {
            Issue.record("Expected live Bean 9-bar waveform frames in ipc.shm")
        }

        store.beanManager.deliverGattNotify(
            IOSBeanSimCrypto.buildRxFrame(status: 0x01, cmdType: 0x18, cmdId: 0x82, payload: Data([0x00])),
            now: Millis(rawValue: 3_000)
        )
        store.stepAnkerBeanSession(now: Millis(rawValue: 3_150))
        #expect(store.beanStatus.phase == .drainingTail)

        store.stepAnkerBeanSession(now: Millis(rawValue: 3_400))
        #expect(store.beanStatus.phase == .readyIdle)
        #expect(store.engineState == .armedStandby)

        store.stepAnkerBeanSession(now: Millis(rawValue: 4_700))
        let deleteWrite = try #require(IOSBeanSimCrypto.popNextWrite(from: store.beanManager))
        #expect(deleteWrite[5] == 0x1A && deleteWrite[6] == 0x10)

        store.beanManager.deliverDisconnected(now: Millis(rawValue: 5_000))
        store.stepAnkerBeanSession(now: Millis(rawValue: 5_600))
        #expect(store.beanManager.pollTransportCommand() == .startScan)
        let rotatedUUID = "9911AA22-BB33-CC44-DD55-EE6677889900"
        store.beanManager.deliverDiscovery(
            peripheralId: rotatedUUID,
            localName: nil,
            rssi: -40,
            serviceMatched: false,
            manufacturerData: d3200Mfr,
            now: Millis(rawValue: 5_700)
        )
        #expect(store.beanManager.pollTransportCommand() == .stopScan)
        #expect(
            store.beanManager.pollTransportCommand()
                == .connect(
                    targetMac: [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F],
                    peripheralHint: rotatedUUID
                )
        )

        store.unpairAnkerBean(now: Millis(rawValue: 6_000))
        #expect(store.beanStatus.phase == .unpaired)
        #expect(!store.beanManager.hasPersistedBeanPairing)
    }
}

private enum IOSBeanSimCrypto {
    static let real0488InfoIdleHex =
        "09FF00000101014B00"
        + "01090130342E383833323030303037663164336539663466"
        + "00F1A3030070A30300312E322E3207212121212121320001"
        + "00000030332E303601000000000000000021"

    static let real0488FileList92BHex =
        "09FF0000011B0E5C00"
        + "0600"
        + "9690746775997467A4A72200"
        + "0AA0776731A07767A4970000"
        + "174C7A67674C7A6754FB0000"
        + "A14C7A67CC4C7A676C9D0000"
        + "344D7A67354D7A67A4060000"
        + "544D7A67DF4F7A67D8EB0900"
        + "0000000000000000"
        + "20"

    static let real0488OpusFrameHex =
        "bc8969551dfbfc0e91c70d123c75e36ca7ca01d7a25152ea21b963e663f3fa4e"
        + "abcb21a6b16c4592bad85620995e55437f8f6b2bc6c1cdd60b77e85c5eae846d"
        + "e3585a664fa86144290ed9ee9978ff6c4c637b108ee6b5e017f94a01715731d1"
        + "f291ee86d07cec90bf115d8b009cc79214592bc61f864df06fe99d66e23427d4"
        + "cd6ff47197e78b0586a3c876fd475eac5cf33959121bedba0696b055f77f81cf"

    static func decodeHex(_ hex: String) -> Data {
        let chars = Array(hex.utf8).filter { !Character(UnicodeScalar($0)).isWhitespace }
        var out = Data(capacity: chars.count / 2)
        var idx = 0
        while idx + 1 < chars.count {
            let pair = String(decoding: [chars[idx], chars[idx + 1]], as: UTF8.self)
            out.append(UInt8(pair, radix: 16) ?? 0)
            idx += 2
        }
        return out
    }

    static func buildRxFrame(status: UInt8, cmdType: UInt8, cmdId: UInt8, payload: Data) -> Data {
        let total = UInt16(10 + payload.count)
        var raw = Data(capacity: Int(total))
        raw.append(contentsOf: [0x09, 0xFF, 0x00, 0x00])
        raw.append(status)
        raw.append(cmdType)
        raw.append(cmdId)
        raw.append(UInt8(total & 0xFF))
        raw.append(UInt8((total >> 8) & 0xFF))
        raw.append(payload)
        var sum: UInt8 = 0
        for byte in raw {
            sum &+= byte
        }
        raw.append(sum)
        return raw
    }

    static func makeDeviceEcdhReply(hostUncompressedPubKey: Data) throws -> (payload: Data, sessionKey: Data) {
        let devicePriv = P256.KeyAgreement.PrivateKey()
        let hostPub = try P256.KeyAgreement.PublicKey(x963Representation: hostUncompressedPubKey)
        let shared = try devicePriv.sharedSecretFromKeyAgreement(with: hostPub)
        let rawShared = shared.withUnsafeBytes { Data($0) }
        let saltAndInfo = Data([0x01, 0x02, 0x03])
        let derived = HKDF<SHA256>.deriveKey(
            inputKeyMaterial: SymmetricKey(data: rawShared),
            salt: saltAndInfo,
            info: saltAndInfo,
            outputByteCount: 32
        )
        let sessionKey = derived.withUnsafeBytes { Data($0) }
        var payload = Data(capacity: 97)
        payload.append(devicePriv.publicKey.x963Representation)
        payload.append(rawShared)
        return (payload, sessionKey)
    }

    static func aes256Ctr(key: Data, iv: Data, input: Data) -> Data {
        var cryptor: CCCryptorRef?
        let createStatus = key.withUnsafeBytes { keyPtr in
            iv.withUnsafeBytes { ivPtr in
                CCCryptorCreateWithMode(
                    CCOperation(kCCEncrypt),
                    CCMode(kCCModeCTR),
                    CCAlgorithm(kCCAlgorithmAES),
                    CCPadding(ccNoPadding),
                    ivPtr.baseAddress,
                    keyPtr.baseAddress,
                    key.count,
                    nil,
                    0,
                    0,
                    CCModeOptions(kCCModeOptionCTR_BE),
                    &cryptor
                )
            }
        }
        guard createStatus == kCCSuccess, let cryptor else { return Data() }
        defer { CCCryptorRelease(cryptor) }
        var out = Data(count: input.count)
        var moved: Int = 0
        _ = out.withUnsafeMutableBytes { outPtr in
            input.withUnsafeBytes { inPtr in
                CCCryptorUpdate(
                    cryptor,
                    inPtr.baseAddress,
                    input.count,
                    outPtr.baseAddress,
                    input.count,
                    &moved
                )
            }
        }
        return out.prefix(moved)
    }

    static func buildEncryptedFileHeadRx(
        fileId: UInt32,
        sessionKey: Data,
        fileKey: Data,
        fileNonce: Data
    ) -> Data {
        let sessionNonce = Data(repeating: 0x42, count: 16)
        var plainKeyMaterial = Data("soundcored3200".utf8)
        plainKeyMaterial.append(fileKey)
        let wrapped = aes256Ctr(key: sessionKey, iv: sessionNonce, input: plainKeyMaterial)

        var payload = Data(capacity: 87)
        var idLE = fileId.littleEndian
        withUnsafeBytes(of: &idLE) { payload.append(contentsOf: $0) }
        var inProgressLE = UInt32.max.littleEndian
        withUnsafeBytes(of: &inProgressLE) { payload.append(contentsOf: $0) }
        payload.append(fileNonce)
        payload.append(wrapped)
        payload.append(sessionNonce)
        payload.append(0x00)
        return buildRxFrame(status: 0x01, cmdType: 0x1A, cmdId: 0x07, payload: payload)
    }

    static func buildEncryptedAudioSliceRx(
        sequence: UInt32,
        flags: UInt8,
        fileKey: Data,
        fileNonce: Data,
        opusFrame160: Data
    ) -> Data {
        var iv = Data(fileNonce.prefix(12))
        var blockCounterBE = (sequence * 10).bigEndian
        withUnsafeBytes(of: &blockCounterBE) { iv.append(contentsOf: $0) }
        let ciphertext = aes256Ctr(key: fileKey, iv: iv, input: opusFrame160)

        var unit = Data(capacity: 166)
        var seqLE = sequence.littleEndian
        withUnsafeBytes(of: &seqLE) { unit.append(contentsOf: $0) }
        unit.append(flags)
        unit.append(ciphertext)
        unit.append(0x00)
        return buildRxFrame(status: 0x01, cmdType: 0x1A, cmdId: 0x08, payload: unit)
    }

    static func popNextWrite(from manager: AnkerBeanBluetoothManager) -> Data? {
        while let cmd = manager.pollTransportCommand() {
            if case let .writeGatt(bytes) = cmd {
                return bytes
            }
        }
        return nil
    }
}
