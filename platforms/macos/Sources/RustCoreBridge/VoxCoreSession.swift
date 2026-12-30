import CoreMLANEBridge
import Darwin
import Foundation
import VoxFlowFFI

/// Upward host callbacks invoked by `libvoxflow_ffi` for IME preedit, commit, undo, HUD updates, and clipboard fallback.
public protocol VoxClientCallbackSink: AnyObject, Sendable {
    func onSetPreedit(_ preeditText: String) -> Bool
    func onClearPreedit() -> Bool
    func onCommitText(_ committedText: String, replaceSelection: Bool) -> Bool
    func onReplaceLastCommit(oldText: String, newText: String) -> Bool
    func onHudUpdate(_ snapshot: HudCapsuleSnapshot)
    func onClipboardFallback(_ text: String) -> Bool
}

/// Thread-safe Swift 6.3 wrapper around `VfSessionHandle` (`include/voxflow.h`) bridging `CoreMLANERunner` and host IME/HUD callbacks.
public final class VoxCoreSession: @unchecked Sendable {
    private let lock = NSRecursiveLock()
    private let aneRunner: CoreMLANERunner?
    private var rawHandle: OpaquePointer?
    private var shadowQwenPolishMode: DebugQwenPolishMode = .auto

    /// Verifies that the linked `libvoxflow_ffi` C99 ABI matches `VF_ABI_VERSION` (`1`).
    public static var linkedABIVersion: UInt32 {
        vf_ffi_abi_version()
    }

    public init(
        aneRunner: CoreMLANERunner?,
        clientSink: (any VoxClientCallbackSink)?
    ) throws {
        let expectedABI = UInt32(VF_ABI_VERSION)
        let actualABI = vf_ffi_abi_version()
        guard actualABI == expectedABI else {
            throw VoxCoreFFIError(
                rawCode: VoxFFIStatus.invalidValue.rawValue,
                detail: "ABI mismatch: expected \(expectedABI), got \(actualABI)"
            )
        }
        self.aneRunner = aneRunner

        var createdHandle: OpaquePointer?

        var neuralVTable = VfNeuralBackendVTable()
        var hasNeural = false
        if let runner = aneRunner {
            let neuralBox = NeuralTrampolineContext(runner: runner)
            neuralVTable = Self.makeNeuralVTable(retainedContext: Unmanaged.passRetained(neuralBox))
            hasNeural = true
        }

        var clientCallbacks = VfClientCallbacks()
        var hasClient = false
        if let sink = clientSink {
            let clientBox = ClientTrampolineContext(sink: sink)
            clientCallbacks = Self.makeClientCallbacks(retainedContext: Unmanaged.passRetained(clientBox))
            hasClient = true
        }

        let status: Int32 = withUnsafePointer(to: &neuralVTable) { neuralPtr in
            withUnsafePointer(to: &clientCallbacks) { clientPtr in
                vf_session_create(
                    hasNeural ? neuralPtr : nil,
                    hasClient ? clientPtr : nil,
                    &createdHandle
                )
            }
        }

        if status != VoxFFIStatus.ok.rawValue || createdHandle == nil {
            if hasNeural, let ptr = neuralVTable.user_data {
                Unmanaged<NeuralTrampolineContext>.fromOpaque(ptr).release()
            }
            if hasClient, let ptr = clientCallbacks.user_data {
                Unmanaged<ClientTrampolineContext>.fromOpaque(ptr).release()
            }
            throw Self.readLastFFIError(status: status)
        }

        self.rawHandle = createdHandle
    }

    deinit {
        lock.lock()
        let handle = rawHandle
        rawHandle = nil
        lock.unlock()
        if let handle {
            vf_session_destroy(handle)
        }
    }

    /// Loads `UserLexiconEntry` items as UTF-8 JSON into hotword biasing and Tier-1 post-snap.
    public func setHotwords(_ entries: [UserLexiconEntry]) throws {
        let data = try JSONEncoder().encode(entries)
        try withLockedHandle { handle in
            let rc: Int32 = data.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: CChar.self)
                return vf_session_set_hotwords_json(handle, ptr, rawBuf.count)
            }
            try Self.checkStatus(rc)
        }
        aneRunner?.setHotwordsJSON(String(decoding: data, as: UTF8.self))
    }

    /// Starts session capture at `t = 0 ms` with the active editor & caret context snapshot.
    public func triggerDown(
        at now: MonotonicMillis = .now(),
        context: EditorContextSnapshot
    ) throws {
        try withLockedHandle { handle in
            let rc = Self.withCContextSnapshot(context) { cCtxPtr in
                vf_session_trigger_down(handle, now.rawValue, cCtxPtr)
            }
            try Self.checkStatus(rc)
        }
    }

    /// Releases trigger (`< 220 ms` latches Toggle-to-Talk; `>= 220 ms` seals Push-to-Talk utterance).
    public func triggerUp(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_trigger_up(handle, now.rawValue))
        }
    }

    /// Enters `HandsFreeLocked` continuous sentence-commit mode via double-tap.
    public func doubleTap(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_double_tap(handle, now.rawValue))
        }
    }

    /// Enters `HandsFreeLocked` mode directly with an active editor context snapshot.
    public func swipeUpLock(
        at now: MonotonicMillis = .now(),
        context: EditorContextSnapshot
    ) throws {
        try withLockedHandle { handle in
            let rc = Self.withCContextSnapshot(context) { cCtxPtr in
                vf_session_swipe_up_lock(handle, now.rawValue, cCtxPtr)
            }
            try Self.checkStatus(rc)
        }
    }

    /// Universal `< 1 ms` `Esc` cancel from any state, clearing preedit, closing mic, and advancing `SessionId`.
    public func cancel(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_cancel(handle, now.rawValue))
        }
    }

    /// Commits active `ToggleToTalk` or `HandsFreeLocked` speech on `Enter`.
    public func enterPressed(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_enter_pressed(handle, now.rawValue))
        }
    }

    /// Feeds standby PCM Float32 samples into the `300 ms` circular pre-roll buffer while idle.
    public func feedPrerollPCM(
        samples: UnsafeBufferPointer<Float>,
        sampleRate: SampleRateHz = .nominal16kHz
    ) throws {
        guard !samples.isEmpty else { return }
        try withLockedHandle { handle in
            let rc = vf_session_feed_preroll_pcm(
                handle,
                samples.baseAddress,
                samples.count,
                sampleRate.rawValue
            )
            try Self.checkStatus(rc)
        }
    }

    /// Streams live PCM Float32 samples into VAD, 9-bar waveform meter, and streaming ANE ASR.
    public func pushAudio(
        samples: UnsafeBufferPointer<Float>,
        sampleRate: SampleRateHz = .nominal16kHz,
        at now: MonotonicMillis = .now()
    ) throws {
        guard !samples.isEmpty else { return }
        try withLockedHandle { handle in
            let rc = vf_session_push_audio(
                handle,
                samples.baseAddress,
                samples.count,
                sampleRate.rawValue,
                now.rawValue
            )
            try Self.checkStatus(rc)
        }
    }

    /// Executes Two-Stage `⌘Z` Undo within `<= 4 s` (`polished -> raw -> empty`).
    public func undo(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_undo(handle, now.rawValue))
        }
    }

    /// Observes post-commit surrounding editor text within `15 s` for implicit `UserLexicon` learning.
    public func observeSurroundingEdit(
        editedText: String,
        at now: MonotonicMillis = .now()
    ) throws {
        try withLockedHandle { handle in
            let utf8 = Array(editedText.utf8)
            let rc = utf8.withUnsafeBufferPointer { buf -> Int32 in
                guard let base = buf.baseAddress else {
                    return vf_session_observe_surrounding_edit(handle, now.rawValue, nil, 0)
                }
                return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                    vf_session_observe_surrounding_edit(handle, now.rawValue, ptr, buf.count)
                }
            }
            try Self.checkStatus(rc)
        }
    }

    /// Rescues and commits already-captured speech when the active microphone disconnects mid-utterance (`break-ui` #12).
    public func micDisconnected(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_mic_disconnected(handle, now.rawValue))
        }
    }

    /// Advances monotonic timers (`4 s` undo/notice window, `15 s` post-commit watch, HUD elapsed clock).
    public func tickTimer(at now: MonotonicMillis = .now()) throws {
        try withLockedHandle { handle in
            try Self.checkStatus(vf_session_tick_timer(handle, now.rawValue))
        }
    }

    /// Current `VoxSessionStateTag` (`idle` if destroyed).
    public var stateTag: VoxSessionStateTag {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return .idle }
        return VoxSessionStateTag(rawValue: vf_session_state_tag(handle)) ?? .idle
    }

    /// Active monotonic `VoxSessionID` (`0` when `idle` or `notice`).
    public var currentSessionID: VoxSessionID {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return VoxSessionID(0) }
        return VoxSessionID(vf_session_current_id(handle))
    }

    /// True iff active session microphone capture is open (`false` whenever `idle`, enforcing `MicClosedWhenIdle`).
    public var isMicActive: Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return false }
        return vf_session_is_mic_active(handle)
    }

    /// Projects the current HUD capsule view-model at `now`.
    public func hudSnapshot(at now: MonotonicMillis = .now()) throws -> HudCapsuleSnapshot {
        try withLockedHandle { handle in
            var rawSnap = VfHudSnapshot()
            let rc = vf_session_get_hud_snapshot(handle, now.rawValue, &rawSnap)
            try Self.checkStatus(rc)
            return HudCapsuleSnapshot(cSnapshot: rawSnap)
        }
    }

    /// Number of non-secure committed transcripts retained in session history (`0` for password fields).
    public var historyCount: Int {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return 0 }
        return Int(vf_session_history_count(handle))
    }

    /// Number of queued post-commit edit observations awaiting lexicon ingestion.
    public var pendingObservationCount: Int {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return 0 }
        return Int(vf_session_observation_count(handle))
    }

    /// Drains all queued `CommitObservation` JSON payloads emitted by the 15-second post-commit diff learner.
    public func drainObservationsJSON() throws -> [String] {
        try withLockedHandle { handle in
            var drained: [String] = []
            while vf_session_observation_count(handle) > 0 {
                var capacity = 1024
                var written: Int = 0
                var buffer = [CChar](repeating: 0, count: capacity)
                var rc = vf_session_pop_observation_json(handle, &buffer, capacity, &written)

                if rc == VoxFFIStatus.bufferTooSmall.rawValue && written > 0 {
                    capacity = written + 2
                    buffer = [CChar](repeating: 0, count: capacity)
                    written = 0
                    rc = vf_session_pop_observation_json(handle, &buffer, capacity, &written)
                }
                try Self.checkStatus(rc)
                if written == 0 {
                    break
                }
                let bytes = buffer.prefix(min(written, buffer.count)).map { UInt8(bitPattern: $0) }
                drained.append(String(decoding: bytes, as: UTF8.self))
            }
            return drained
        }
    }

    /// Advances `D3200` timers, synchronizes capture intent, and pumps `16 kHz` conditioned Bean PCM into this session under a deadlock-free lock order (`VoxCoreSession` -> `VoxBeanSession`).
    public func driveBean(
        _ bean: VoxBeanSession,
        hostWantsCapture: Bool,
        at now: MonotonicMillis = .now()
    ) throws -> BeanDriveSnapshot {
        try withLockedHandle { sessionHandle in
            try bean.withLockedRawHandle { beanHandle in
                var rawOutcome = VfBeanDriveOutcome()
                let rc = vf_bean_drive_session(
                    beanHandle,
                    sessionHandle,
                    hostWantsCapture,
                    now.rawValue,
                    &rawOutcome
                )
                try Self.checkStatus(rc)
                return BeanDriveSnapshot(cOutcome: rawOutcome)
            }
        }
    }

    /// Overrides the active `DebugQwenPolishMode` (`VF_QWEN_MODE_*`) on this session and linked `CoreMLANERunner`.
    public func setQwenPolishMode(_ mode: DebugQwenPolishMode) {
        lock.lock()
        shadowQwenPolishMode = mode
        if let handle = rawHandle {
            let rc = vf_session_set_qwen_polish_mode(handle, mode.rawValue)
            if rc != VoxFFIStatus.ok.rawValue {
                vf_clear_last_error()
            }
        }
        lock.unlock()
        aneRunner?.qwenPolishModeRaw = mode.rawValue
    }

    /// Active `DebugQwenPolishMode` configured on this session (`.auto` if destroyed).
    public var qwenPolishMode: DebugQwenPolishMode {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return .auto }
        let rawTag = vf_session_get_qwen_polish_mode(handle)
        if let ffiMode = DebugQwenPolishMode(rawValue: rawTag), ffiMode != .auto {
            return ffiMode
        }
        return shadowQwenPolishMode
    }

    /// Evaluates `FastPolishEngine` and optional `ncnn` Qwen SLM (`0.6B`, `2B`, or `4B`) under `qwenMode` and `qwenBackend` via `vf_ncnn_polish_preview_with_backend`, retrying dynamically on `VF_ERR_BUFFER_TOO_SMALL`.
    public static func previewNcnnPolish(
        modelsDirectory: URL?,
        rawText: String,
        profileTag: UInt32,
        selectedText: String = "",
        qwenMode: DebugQwenPolishMode,
        qwenBackend: DebugQwenBackendChoice = .ncnnQwenInt8
    ) -> (text: String, tier: DebugPolishTierTag, latencyMs: UInt64)? {
        let rawUTF8 = Array(rawText.utf8)
        let selectedUTF8 = Array(selectedText.utf8)
        var capacity = max(1024, rawUTF8.count * 4 + 256)
        var buffer = [CChar](repeating: 0, count: capacity)
        var written: Int = 0
        var tierRaw: UInt32 = 0
        var latencyMs: UInt64 = 0

        func callPreview(buf: inout [CChar], cap: Int) -> Int32 {
            buf.withUnsafeMutableBufferPointer { outSlice in
                let outPtr = outSlice.baseAddress
                return withOptionalCString(modelsDirectory?.path) { dirPtr in
                    rawUTF8.withUnsafeBufferPointer { rawSlice in
                        selectedUTF8.withUnsafeBufferPointer { selSlice in
                            let rawPtr = rawSlice.baseAddress?.withMemoryRebound(to: CChar.self, capacity: rawSlice.count) { $0 }
                            let selPtr = selSlice.baseAddress?.withMemoryRebound(to: CChar.self, capacity: selSlice.count) { $0 }
                            return vf_ncnn_polish_preview_with_backend(
                                dirPtr,
                                rawPtr,
                                rawSlice.count,
                                profileTag,
                                selPtr,
                                selSlice.count,
                                qwenMode.rawValue,
                                qwenBackend.rawValue,
                                outPtr,
                                cap,
                                &written,
                                &tierRaw,
                                &latencyMs
                            )
                        }
                    }
                }
            }
        }

        var rc = callPreview(buf: &buffer, cap: capacity)
        if rc == VoxFFIStatus.bufferTooSmall.rawValue && written > 0 {
            capacity = written + 2
            buffer = [CChar](repeating: 0, count: capacity)
            written = 0
            rc = callPreview(buf: &buffer, cap: capacity)
        }
        guard rc == VoxFFIStatus.ok.rawValue else {
            vf_clear_last_error()
            return nil
        }
        let safeCount = min(written, buffer.count)
        let bytes = buffer.prefix(safeCount).map { UInt8(bitPattern: $0) }
        let polished = String(decoding: bytes, as: UTF8.self)
        let tier = DebugPolishTierTag(rawValue: tierRaw) ?? .bypass
        return (text: polished, tier: tier, latencyMs: latencyMs)
    }

    private func withLockedHandle<T>(_ body: (OpaquePointer) throws -> T) throws -> T {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else {
            throw VoxCoreFFIError(
                rawCode: VoxFFIStatus.invalidValue.rawValue,
                detail: "VfSessionHandle already destroyed"
            )
        }
        return try body(handle)
    }

    static func checkFFIStatus(_ status: Int32) throws {
        try checkStatus(status)
    }

    static func makeFFIError(status: Int32) -> VoxCoreFFIError {
        readLastFFIError(status: status)
    }

    private static func checkStatus(_ status: Int32) throws {
        guard status != VoxFFIStatus.ok.rawValue else { return }
        throw readLastFFIError(status: status)
    }

    private static func readLastFFIError(status: Int32) -> VoxCoreFFIError {
        var buffer = [CChar](repeating: 0, count: 512)
        let len = vf_last_error_copy(&buffer, buffer.count)
        vf_clear_last_error()
        let capped = min(Int(len), buffer.count - 1)
        let detail: String
        if capped > 0 {
            let bytes = buffer.prefix(capped).map { UInt8(bitPattern: $0) }
            detail = String(decoding: bytes, as: UTF8.self)
        } else {
            detail = "FFI status \(status)"
        }
        return VoxCoreFFIError(rawCode: status, detail: detail)
    }

    private static func withCContextSnapshot<T>(
        _ snapshot: EditorContextSnapshot,
        _ body: (UnsafePointer<VfContextSnapshot>) -> T
    ) -> T {
        snapshot.appName.withCString { appNamePtr in
            snapshot.appBundleID.withCString { appIDPtr in
                snapshot.windowTitle.withCString { titlePtr in
                    snapshot.localeIdentifier.withCString { localePtr in
                        snapshot.cursorBefore.withCString { beforePtr in
                            snapshot.cursorAfter.withCString { afterPtr in
                                withOptionalCString(snapshot.languageHint) { langHintPtr in
                                    withOptionalCString(snapshot.selectedText) { selectedPtr in
                                        withOptionalCString(snapshot.screenContext) { screenPtr in
                                            var cSnap = VfContextSnapshot(
                                                profile_tag: snapshot.profile.rawValue,
                                                chinese_script_tag: snapshot.chineseScript.rawValue,
                                                app_name: appNamePtr,
                                                app_id: appIDPtr,
                                                window_title: titlePtr,
                                                locale: localePtr,
                                                language_hint: langHintPtr,
                                                cursor_before: beforePtr,
                                                cursor_after: afterPtr,
                                                selected_text: selectedPtr,
                                                screen_context: screenPtr,
                                                is_secure_field: snapshot.isSecureField,
                                                supports_inline_preedit: snapshot.supportsInlinePreedit
                                            )
                                            return withUnsafePointer(to: &cSnap, body)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Quantizes an upstream BF16 `ncnn` decoder (`inParamURL`, `inBinURL`) into 64-element block `WQ801` (`18=801`) INT8 (`outParamURL`, `outBinURL`), repairing upstream `Tencent/ncnn` `tools/modelwriter.h:692` 2-GiB 1-byte signed-int alignment overflow in `qwen3_asr_1.7b`.
    public static func quantizeBf16DecoderToWq801(
        inParamURL: URL,
        inBinURL: URL,
        outParamURL: URL,
        outBinURL: URL
    ) -> Bool {
        inParamURL.path.withCString { inP in
            inBinURL.path.withCString { inB in
                outParamURL.path.withCString { outP in
                    outBinURL.path.withCString { outB in
                        vf_ncnn_quantize_bf16_to_wq801(inP, inB, outP, outB) == VoxFFIStatus.ok.rawValue
                    }
                }
            }
        }
    }

    private static func withOptionalCString<T>(
        _ value: String?,
        _ body: (UnsafePointer<CChar>?) -> T
    ) -> T {
        guard let value else {
            return body(nil)
        }
        return value.withCString { ptr in
            body(ptr)
        }
    }

    private final class NeuralTrampolineContext {
        let runner: CoreMLANERunner
        init(runner: CoreMLANERunner) {
            self.runner = runner
        }
    }

    private final class ClientTrampolineContext {
        weak var sink: (any VoxClientCallbackSink)?
        init(sink: any VoxClientCallbackSink) {
            self.sink = sink
        }
    }

    private static func writeUTF8Output(
        _ string: String,
        outBuffer: UnsafeMutablePointer<CChar>?,
        outCapacity: Int,
        outWritten: UnsafeMutablePointer<Int>?
    ) -> Int32 {
        let utf8 = Array(string.utf8)
        outWritten?.pointee = utf8.count
        if utf8.isEmpty {
            if let outBuffer, outCapacity > 0 {
                outBuffer[0] = 0
            }
            return VoxFFIStatus.ok.rawValue
        }
        guard let outBuffer, outCapacity > utf8.count else {
            return VoxFFIStatus.bufferTooSmall.rawValue
        }
        for (idx, byte) in utf8.enumerated() {
            outBuffer[idx] = CChar(bitPattern: byte)
        }
        outBuffer[utf8.count] = 0
        return VoxFFIStatus.ok.rawValue
    }

    private static func decodeUTF8Slice(_ ptr: UnsafePointer<CChar>?, length: Int) -> String {
        guard let ptr, length > 0 else { return "" }
        let rawPtr = UnsafeRawPointer(ptr).assumingMemoryBound(to: UInt8.self)
        let buffer = UnsafeBufferPointer(start: rawPtr, count: length)
        let trimmedCount = (buffer.last == 0) ? (length - 1) : length
        guard trimmedCount > 0 else { return "" }
        return String(decoding: buffer.prefix(trimmedCount), as: UTF8.self)
    }

    private static func makeNeuralVTable(
        retainedContext: Unmanaged<NeuralTrampolineContext>
    ) -> VfNeuralBackendVTable {
        VfNeuralBackendVTable(
            user_data: retainedContext.toOpaque(),
            vad_frame_samples: 512,
            vad_sample_rate_hz: 16_000,
            vad_prob: { userData, pcmPtr, sampleCount, sampleRateHz, outProb in
                guard let userData, let outProb else {
                    return VoxFFIStatus.invalidValue.rawValue
                }
                guard let pcmPtr, sampleCount > 0 else {
                    outProb.pointee = 0.0
                    return VoxFFIStatus.ok.rawValue
                }
                let ctx = Unmanaged<NeuralTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                let buf = UnsafeBufferPointer(start: pcmPtr, count: sampleCount)
                outProb.pointee = ctx.runner.evaluateVADProbability(pcm: buf, sampleRateHz: sampleRateHz)
                return VoxFFIStatus.ok.rawValue
            },
            stream_push_pcm: { userData, pcmPtr, sampleCount, sampleRateHz, outBuf, outCap, outWritten in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                guard let pcmPtr, sampleCount > 0 else {
                    outWritten?.pointee = 0
                    return VoxFFIStatus.ok.rawValue
                }
                let ctx = Unmanaged<NeuralTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                let buf = UnsafeBufferPointer(start: pcmPtr, count: sampleCount)
                let partial = ctx.runner.pushStreamingPCM(pcm: buf, sampleRateHz: sampleRateHz)
                return VoxCoreSession.writeUTF8Output(
                    partial,
                    outBuffer: outBuf,
                    outCapacity: outCap,
                    outWritten: outWritten
                )
            },
            stream_reset: { userData in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<NeuralTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                ctx.runner.resetStream()
                return VoxFFIStatus.ok.rawValue
            },
            final_transcribe: { userData, outBuf, outCap, outWritten in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<NeuralTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                let transcript = ctx.runner.transcribeFinalUtterance()
                return VoxCoreSession.writeUTF8Output(
                    transcript,
                    outBuffer: outBuf,
                    outCapacity: outCap,
                    outWritten: outWritten
                )
            },
            neural_polish: { userData, rawPtr, rawLen, profileTag, selPtr, selLen, isSecure, outBuf, outCap, outWritten in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<NeuralTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                let rawText = VoxCoreSession.decodeUTF8Slice(rawPtr, length: rawLen)
                let selectedText = VoxCoreSession.decodeUTF8Slice(selPtr, length: selLen)
                let polished = ctx.runner.polishTranscript(
                    rawText: rawText,
                    profileTag: profileTag,
                    selectedText: selectedText,
                    isSecureField: isSecure
                )
                return VoxCoreSession.writeUTF8Output(
                    polished,
                    outBuffer: outBuf,
                    outCapacity: outCap,
                    outWritten: outWritten
                )
            },
            destroy: { userData in
                guard let userData else { return }
                Unmanaged<NeuralTrampolineContext>.fromOpaque(userData).release()
            }
        )
    }

    private static func makeClientCallbacks(
        retainedContext: Unmanaged<ClientTrampolineContext>
    ) -> VfClientCallbacks {
        VfClientCallbacks(
            user_data: retainedContext.toOpaque(),
            on_set_preedit: { userData, utf8Ptr, utf8Len in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<ClientTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                guard let sink = ctx.sink else { return VoxFFIStatus.ok.rawValue }
                let text = VoxCoreSession.decodeUTF8Slice(utf8Ptr, length: utf8Len)
                return sink.onSetPreedit(text) ? VoxFFIStatus.ok.rawValue : VoxFFIStatus.injectionRejected.rawValue
            },
            on_clear_preedit: { userData in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<ClientTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                guard let sink = ctx.sink else { return VoxFFIStatus.ok.rawValue }
                return sink.onClearPreedit() ? VoxFFIStatus.ok.rawValue : VoxFFIStatus.injectionRejected.rawValue
            },
            on_commit_text: { userData, utf8Ptr, utf8Len, replaceSelection in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<ClientTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                guard let sink = ctx.sink else { return VoxFFIStatus.injectionRejected.rawValue }
                let text = VoxCoreSession.decodeUTF8Slice(utf8Ptr, length: utf8Len)
                return sink.onCommitText(text, replaceSelection: replaceSelection)
                    ? VoxFFIStatus.ok.rawValue
                    : VoxFFIStatus.injectionRejected.rawValue
            },
            on_replace_last_commit: { userData, oldPtr, oldLen, newPtr, newLen in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<ClientTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                guard let sink = ctx.sink else { return VoxFFIStatus.injectionRejected.rawValue }
                let oldText = VoxCoreSession.decodeUTF8Slice(oldPtr, length: oldLen)
                let newText = VoxCoreSession.decodeUTF8Slice(newPtr, length: newLen)
                return sink.onReplaceLastCommit(oldText: oldText, newText: newText)
                    ? VoxFFIStatus.ok.rawValue
                    : VoxFFIStatus.injectionRejected.rawValue
            },
            on_hud_update: { userData, snapshotPtr in
                guard let userData, let snapshotPtr else { return }
                let ctx = Unmanaged<ClientTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                let parsed = HudCapsuleSnapshot(cSnapshot: snapshotPtr.pointee)
                ctx.sink?.onHudUpdate(parsed)
            },
            on_clipboard_fallback: { userData, utf8Ptr, utf8Len in
                guard let userData else { return VoxFFIStatus.invalidValue.rawValue }
                let ctx = Unmanaged<ClientTrampolineContext>.fromOpaque(userData).takeUnretainedValue()
                guard let sink = ctx.sink else { return VoxFFIStatus.injectionRejected.rawValue }
                let text = VoxCoreSession.decodeUTF8Slice(utf8Ptr, length: utf8Len)
                return sink.onClipboardFallback(text)
                    ? VoxFFIStatus.ok.rawValue
                    : VoxFFIStatus.injectionRejected.rawValue
            },
            destroy: { userData in
                guard let userData else { return }
                Unmanaged<ClientTrampolineContext>.fromOpaque(userData).release()
            }
        )
    }
}
