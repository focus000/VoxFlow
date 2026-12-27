@_exported import CVoxFlowSharedSHM
import Foundation
import VoxFlowFFI
import os

#if canImport(CoreFoundation)
import CoreFoundation
#endif

#if canImport(ActivityKit)
@preconcurrency import ActivityKit
#endif

/// Branded monotonic session identifier matching `VoxFlowFFI` `SessionId`.
public struct IpcSessionId: RawRepresentable, Hashable, Sendable, Codable {
    public let rawValue: UInt64
    public init(rawValue: UInt64) { self.rawValue = rawValue }
    public static let none = IpcSessionId(rawValue: 0)
}

/// Branded duration or monotonic timestamp in milliseconds.
public struct Millis: RawRepresentable, Hashable, Comparable, Sendable, Codable {
    public let rawValue: UInt64
    public init(rawValue: UInt64) { self.rawValue = rawValue }
    public static func < (lhs: Millis, rhs: Millis) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// Branded acoustic RMS level in dBFS (`[-60.0, 0.0]`).
public struct Decibels: RawRepresentable, Hashable, Comparable, Sendable, Codable {
    public let rawValue: Float
    public init(rawValue: Float) { self.rawValue = rawValue }
    public static func < (lhs: Decibels, rhs: Decibels) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// Branded audio sample rate in Hertz.
public struct SampleRateHz: RawRepresentable, Hashable, Sendable, Codable {
    public let rawValue: UInt32
    public init(rawValue: UInt32) { self.rawValue = rawValue }
    public static let pcm16kHz = SampleRateHz(rawValue: VF_IOS_PCM_SAMPLE_RATE_HZ)
}

/// Inline zero-heap 9-bar perceptual speech energy vector (`[0.0, 1.0]`).
public struct NineBarVector: Hashable, Sendable, Codable {
    public var b0: Float
    public var b1: Float
    public var b2: Float
    public var b3: Float
    public var b4: Float
    public var b5: Float
    public var b6: Float
    public var b7: Float
    public var b8: Float

    public static let zero = NineBarVector(repeating: 0)
    public static let idleFloor = NineBarVector(repeating: 0.08)

    public init(
        b0: Float, b1: Float, b2: Float,
        b3: Float, b4: Float, b5: Float,
        b6: Float, b7: Float, b8: Float
    ) {
        self.b0 = min(max(b0, 0), 1)
        self.b1 = min(max(b1, 0), 1)
        self.b2 = min(max(b2, 0), 1)
        self.b3 = min(max(b3, 0), 1)
        self.b4 = min(max(b4, 0), 1)
        self.b5 = min(max(b5, 0), 1)
        self.b6 = min(max(b6, 0), 1)
        self.b7 = min(max(b7, 0), 1)
        self.b8 = min(max(b8, 0), 1)
    }

    public init(repeating value: Float) {
        let clamped = min(max(value, 0), 1)
        self.init(
            b0: clamped, b1: clamped, b2: clamped,
            b3: clamped, b4: clamped, b5: clamped,
            b6: clamped, b7: clamped, b8: clamped
        )
    }

    public subscript(index: Int) -> Float {
        switch index {
        case 0: b0
        case 1: b1
        case 2: b2
        case 3: b3
        case 4: b4
        case 5: b5
        case 6: b6
        case 7: b7
        case 8: b8
        default: 0
        }
    }

    public var compactLeadingPair: (leading: Float, trailing: Float) {
        let left = max(b1, max(b2, b3))
        let right = max(b5, max(b6, b7))
        return (left, right)
    }
}

/// Exhaustive domain session phase mirrored across `VoxFlowFFI`, `ipc.shm`, and `ActivityKit`.
public enum SharedSessionPhase: UInt32, Sendable, Hashable, Codable {
    case idle = 0
    case capturing = 1
    case polishing = 2
    case injecting = 3
    case committedWatch = 4
    case notice = 5

    public init(ffiTag: UInt32) {
        self = SharedSessionPhase(rawValue: ffiTag) ?? .idle
    }
}

/// Single-trigger activation mode (`220ms` hysteresis + `28pt` rubber-banded swipe-up lock).
public enum SharedTriggerMode: UInt32, Sendable, Hashable, Codable {
    case pushToTalk = 0
    case toggleToTalk = 1
    case handsFreeLocked = 2

    public init(ffiTag: UInt32) {
        self = SharedTriggerMode(rawValue: ffiTag) ?? .pushToTalk
    }
}

/// Target application context profile detected from `UITextDocumentProxy` traits.
public enum SharedContextProfile: UInt32, Sendable, Hashable, Codable {
    case proseDocument = 0
    case codeIde = 1
    case terminalCli = 2
    case chatMessaging = 3
    case email = 4
    case selectedTextCommand = 5

    public init(ffiTag: UInt32) {
        self = SharedContextProfile(rawValue: ffiTag) ?? .proseDocument
    }

    public var badgeTitle: String {
        switch self {
        case .proseDocument: "Prose"
        case .codeIde: "Code"
        case .terminalCli: "Shell"
        case .chatMessaging: "Chat"
        case .email: "Mail"
        case .selectedTextCommand: "Rewrite"
        }
    }
}

/// Keyboard -> App IPC command tags matching `VfIosIpcCommandTag`.
public enum SharedIpcCommand: UInt32, Sendable, Hashable {
    case none = 0
    case triggerDown = 1
    case triggerUp = 2
    case swipeUpLock = 3
    case doubleTap = 4
    case cancel = 5
    case enterCommit = 6
    case twoStageUndo = 7
    case surroundingEdit = 8
    case toggleMute = 9
    case endSession = 10
}

/// Two-Stage Undo state (`polished -> raw -> empty`).
public enum SharedUndoStage: UInt8, Sendable, Hashable, Codable {
    case none = 0
    case polishedActive = 1
    case revertedToRaw = 2
}

/// Non-blocking status notices surfaced on the `44pt` Voice Bar.
public enum SharedNoticeKind: UInt8, Sendable, Hashable, Codable {
    case none = 0
    case micDisconnectedRescued = 1
    case clipboardFallback = 2
    case secureFieldShield = 3

    public var voiceBarCopy: String {
        switch self {
        case .none: ""
        case .micDisconnectedRescued: "Mic disconnected. Committed captured speech."
        case .clipboardFallback: "Copied transcript to clipboard."
        case .secureFieldShield: "Secure field active. History and learning off."
        }
    }
}

/// Tear-free 60/120Hz waveform snapshot read from `ipc.shm`.
public struct SharedWaveformSnapshot: Sendable, Hashable, Codable {
    public let frameSeq: UInt64
    public let sessionId: IpcSessionId
    public let elapsed: Millis
    public let rms: Decibels
    public let bars: NineBarVector

    public init(
        frameSeq: UInt64,
        sessionId: IpcSessionId,
        elapsed: Millis,
        rms: Decibels,
        bars: NineBarVector
    ) {
        self.frameSeq = frameSeq
        self.sessionId = sessionId
        self.elapsed = elapsed
        self.rms = rms
        self.bars = bars
    }
}

/// Active editor field context captured by `VoxFlowKeyboardExtension` and sent over `ipc.shm`.
public struct SharedFieldContext: Sendable, Hashable {
    public let cmdGen: UInt64
    public let timestamp: Millis
    public let command: SharedIpcCommand
    public let keyboardTypeTag: UInt32
    public let profile: SharedContextProfile
    public let chineseScriptTag: UInt32
    public let isSecureTextEntry: Bool
    public let supportsMarkedText: Bool
    public let hasFullAccess: Bool
    public let hostBundleId: String
    public let beforeInput: String
    public let afterInput: String
    public let selectedText: String

    public init(
        cmdGen: UInt64 = 0,
        timestamp: Millis,
        command: SharedIpcCommand,
        keyboardTypeTag: UInt32,
        profile: SharedContextProfile,
        chineseScriptTag: UInt32 = 0,
        isSecureTextEntry: Bool,
        supportsMarkedText: Bool,
        hasFullAccess: Bool,
        hostBundleId: String,
        beforeInput: String,
        afterInput: String,
        selectedText: String
    ) {
        self.cmdGen = cmdGen
        self.timestamp = timestamp
        self.command = command
        self.keyboardTypeTag = keyboardTypeTag
        self.profile = profile
        self.chineseScriptTag = chineseScriptTag
        self.isSecureTextEntry = isSecureTextEntry
        self.supportsMarkedText = supportsMarkedText
        self.hasFullAccess = hasFullAccess
        self.hostBundleId = hostBundleId
        self.beforeInput = beforeInput
        self.afterInput = afterInput
        self.selectedText = selectedText
    }
}

/// Streaming ghost partial and atomic polished commit payload read by `VoxFlowKeyboardExtension`.
public struct SharedTranscriptSnapshot: Sendable, Hashable {
    public let sessionId: IpcSessionId
    public let commitGen: UInt64
    public let partialGen: UInt64
    public let phase: SharedSessionPhase
    public let triggerMode: SharedTriggerMode
    public let signalTag: UInt32
    public let contextProfile: SharedContextProfile
    public let undoStage: SharedUndoStage
    public let replaceSelection: Bool
    public let secureLock: Bool
    public let notice: SharedNoticeKind
    public let badgeLabel: String
    public let elapsedLabel: String
    public let partialText: String
    public let rawTranscript: String
    public let polishedCommitText: String
}

/// Implicit `UserLexicon` post-commit correction learned from 15s `documentContextBeforeInput` diffs.
public struct LearnedLexiconObservation: Sendable, Hashable, Codable, Identifiable {
    public let seq: UInt64
    public let original: String
    public let corrected: String

    public var id: UInt64 { seq }

    public init(seq: UInt64, original: String, corrected: String) {
        self.seq = seq
        self.original = original
        self.corrected = corrected
    }
}

/// Errors emitted when opening or reading the `256 KB` App Group shared memory ring.
public enum SharedRingError: Error, Sendable, Equatable {
    case appGroupContainerUnavailable(String)
    case openFailed(status: Int32, path: String)
    case corruptPayload(status: Int32)
}

/// Result of a non-blocking 120Hz `SeqLock` read (`busy` preserves previous UI frame with `0ms` hitch).
public enum SeqLockReadResult<Value: Sendable>: Sendable {
    case value(Value)
    case busy
}

/// Unique non-copyable owner of a `256 KB` `MAP_SHARED` `ipc.shm` file descriptor (`write-swift` `~Copyable`).
public struct ShmFileMapping: ~Copyable {
    fileprivate var raw: VfIosShmRegion

    public init(path: String, createIfMissing: Bool) throws(SharedRingError) {
        var region = VfIosShmRegion()
        let rc = path.withCString { cPath in
            vf_ios_shm_open(&region, cPath, createIfMissing)
        }
        guard rc == VF_IOS_SHM_OK.rawValue else {
            throw .openFailed(status: rc, path: path)
        }
        self.raw = region
    }

    public consuming func close() {
        vf_ios_shm_close(&raw)
    }

    deinit {
        var regionCopy = raw
        vf_ios_shm_close(&regionCopy)
    }
}

/// Ergonomic Swift 6.3 lock-free `SeqLock` ring wrapper over `group.com.voxflow.shared/ipc.shm` (`256 KB`).
public final class VoxFlowSharedRing: @unchecked Sendable {
    public static let defaultAppGroupIdentifier = "group.com.voxflow.shared"
    public static let appGroupInfoPlistKey = "VoxFlowAppGroup"

    /// Resolves the active App Group identifier from an `Info.plist` value. Defaults to `group.com.voxflow.shared` when unset or unexpanded.
    public static func resolveAppGroupIdentifier(infoValue: String?) -> String {
        guard let trimmed = infoValue?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty,
              !trimmed.contains("$(")
        else {
            return defaultAppGroupIdentifier
        }
        return trimmed
    }

    public static var appGroupIdentifier: String {
        resolveAppGroupIdentifier(
            infoValue: Bundle.main.object(forInfoDictionaryKey: appGroupInfoPlistKey) as? String
        )
    }

    public static let shmFileName = "ipc.shm"
    public static let totalSlabBytes = Int(VF_IOS_SHM_TOTAL_BYTES)
    public static let maxExtensionDirtyRamBytes: UInt64 = 24 * 1024 * 1024

    private var mapping: ShmFileMapping
    private let logger = Logger(subsystem: "com.voxflow.ios.ipc", category: "SharedRing")

    public init(shmURL: URL, createIfMissing: Bool) throws(SharedRingError) {
        self.mapping = try ShmFileMapping(path: shmURL.path(percentEncoded: false), createIfMissing: createIfMissing)
    }

    public convenience init(createIfMissing: Bool = true) throws(SharedRingError) {
        guard let groupURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: Self.appGroupIdentifier
        ) else {
            throw .appGroupContainerUnavailable(Self.appGroupIdentifier)
        }
        let shmURL = groupURL.appending(path: Self.shmFileName, directoryHint: .notDirectory)
        try self.init(shmURL: shmURL, createIfMissing: createIfMissing)
    }

    public static func monotonicNanoseconds() -> UInt64 {
        vf_ios_monotonic_ns()
    }

    public static func monotonicMillis() -> Millis {
        Millis(rawValue: vf_ios_monotonic_ns() / 1_000_000)
    }

    public func writeContainingAppHeartbeat(
        phase: SharedSessionPhase,
        statusFlags: UInt32,
        sessionId: IpcSessionId,
        nowNs: UInt64 = vf_ios_monotonic_ns()
    ) {
        vf_ios_shm_write_app_heartbeat(
            &mapping.raw,
            phase.rawValue,
            statusFlags,
            sessionId.rawValue,
            nowNs
        )
    }

    public func isContainingAppWarm(
        nowNs: UInt64 = vf_ios_monotonic_ns(),
        maxStaleNs: UInt64 = 2_500_000_000
    ) -> Bool {
        vf_ios_shm_is_app_warm(&mapping.raw, nowNs, maxStaleNs)
    }

    public func publishWaveform(_ snapshot: SharedWaveformSnapshot) {
        var frame = VfIosWaveformFrame()
        frame.frame_seq = snapshot.frameSeq
        frame.session_id = snapshot.sessionId.rawValue
        frame.elapsed_ms = snapshot.elapsed.rawValue
        frame.rms_dbfs = snapshot.rms.rawValue
        frame.bars = (
            snapshot.bars.b0, snapshot.bars.b1, snapshot.bars.b2,
            snapshot.bars.b3, snapshot.bars.b4, snapshot.bars.b5,
            snapshot.bars.b6, snapshot.bars.b7, snapshot.bars.b8
        )
        _ = vf_ios_shm_write_waveform(&mapping.raw, &frame)
    }

    public func readWaveform(maxRetries: UInt32 = 32) throws(SharedRingError) -> SeqLockReadResult<SharedWaveformSnapshot> {
        var frame = VfIosWaveformFrame()
        let rc = vf_ios_shm_read_waveform(&mapping.raw, &frame, maxRetries)
        if rc == VF_IOS_SHM_BUSY.rawValue {
            return .busy
        }
        guard rc == VF_IOS_SHM_OK.rawValue else {
            logger.error("Waveform SeqLock integrity error code=\(rc, privacy: .public)")
            throw .corruptPayload(status: rc)
        }
        let b = frame.bars
        let vector = NineBarVector(
            b0: b.0, b1: b.1, b2: b.2,
            b3: b.3, b4: b.4, b5: b.5,
            b6: b.6, b7: b.7, b8: b.8
        )
        return .value(
            SharedWaveformSnapshot(
                frameSeq: frame.frame_seq,
                sessionId: IpcSessionId(rawValue: frame.session_id),
                elapsed: Millis(rawValue: frame.elapsed_ms),
                rms: Decibels(rawValue: frame.rms_dbfs),
                bars: vector
            )
        )
    }

    @discardableResult
    public func publishFieldContext(_ context: SharedFieldContext, notifyDarwin: Bool = true) -> UInt64 {
        var cmdGen: UInt64 = 0
        let hbUTF8 = Array(context.hostBundleId.utf8)
        let bfUTF8 = Array(context.beforeInput.utf8)
        let afUTF8 = Array(context.afterInput.utf8)
        let slUTF8 = Array(context.selectedText.utf8)

        hbUTF8.withUnsafeBytes { hbRaw in
            bfUTF8.withUnsafeBytes { bfRaw in
                afUTF8.withUnsafeBytes { afRaw in
                    slUTF8.withUnsafeBytes { slRaw in
                        var input = VfIosFieldContextInput()
                        input.timestamp_ms = context.timestamp.rawValue
                        input.cmd_tag = context.command.rawValue
                        input.keyboard_type = context.keyboardTypeTag
                        input.profile_tag = context.profile.rawValue
                        input.chinese_script_tag = context.chineseScriptTag
                        input.is_secure_text_entry = context.isSecureTextEntry
                        input.supports_marked_text = context.supportsMarkedText
                        input.has_full_access = context.hasFullAccess
                        input.host_bundle_utf8 = hbRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                        input.host_bundle_len = hbRaw.count
                        input.before_input_utf8 = bfRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                        input.before_input_len = bfRaw.count
                        input.after_input_utf8 = afRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                        input.after_input_len = afRaw.count
                        input.selected_text_utf8 = slRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                        input.selected_text_len = slRaw.count
                        _ = vf_ios_shm_write_field_context(&mapping.raw, &input, &cmdGen)
                    }
                }
            }
        }
        if notifyDarwin {
            postDarwinNotification(channel: .command)
        }
        return cmdGen
    }

    public func readFieldContext(maxRetries: UInt32 = 128) throws(SharedRingError) -> SeqLockReadResult<SharedFieldContext> {
        var slot = VfIosFieldContextSlot()
        let rc = vf_ios_shm_read_field_context(&mapping.raw, &slot, maxRetries)
        if rc == VF_IOS_SHM_BUSY.rawValue {
            return .busy
        }
        guard rc == VF_IOS_SHM_OK.rawValue else {
            logger.error("FieldContext SeqLock integrity error code=\(rc, privacy: .public)")
            throw .corruptPayload(status: rc)
        }

        let hostBundle = withUnsafeBytes(of: &slot.host_bundle_utf8) { raw in
            Self.decodeUTF8Slice(raw, byteCount: Int(slot.host_bundle_len))
        }
        let beforeLen = Int(slot.before_len)
        let afterLen = Int(slot.after_len)
        let selectedLen = Int(slot.selected_len)
        let (before, after, selected) = withUnsafePointer(to: slot) { ptr in
            (
                Self.decodeUTF8Pointer(
                    vf_ios_field_context_before_ptr(ptr),
                    byteCount: beforeLen,
                    maxCapacity: Int(VF_IOS_BEFORE_INPUT_CAP)
                ),
                Self.decodeUTF8Pointer(
                    vf_ios_field_context_after_ptr(ptr),
                    byteCount: afterLen,
                    maxCapacity: Int(VF_IOS_AFTER_INPUT_CAP)
                ),
                Self.decodeUTF8Pointer(
                    vf_ios_field_context_selected_ptr(ptr),
                    byteCount: selectedLen,
                    maxCapacity: Int(VF_IOS_SELECTED_TEXT_CAP)
                )
            )
        }

        return .value(
            SharedFieldContext(
                cmdGen: slot.cmd_gen,
                timestamp: Millis(rawValue: slot.timestamp_ms),
                command: SharedIpcCommand(rawValue: slot.cmd_tag) ?? .none,
                keyboardTypeTag: slot.keyboard_type,
                profile: SharedContextProfile(ffiTag: slot.profile_tag),
                chineseScriptTag: slot.chinese_script_tag,
                isSecureTextEntry: slot.is_secure_text_entry != 0,
                supportsMarkedText: slot.supports_marked_text != 0,
                hasFullAccess: slot.has_full_access != 0,
                hostBundleId: hostBundle,
                beforeInput: before,
                afterInput: after,
                selectedText: selected
            )
        )
    }

    public func publishTranscript(
        sessionId: IpcSessionId,
        isNewPartial: Bool,
        isNewCommit: Bool,
        phase: SharedSessionPhase,
        triggerMode: SharedTriggerMode,
        signalTag: UInt32,
        contextProfile: SharedContextProfile,
        undoStage: SharedUndoStage,
        replaceSelection: Bool,
        secureLock: Bool,
        notice: SharedNoticeKind = .none,
        badgeLabel: String,
        elapsedLabel: String,
        partialText: String,
        rawTranscript: String,
        polishedCommitText: String,
        notifyDarwin: Bool = true
    ) {
        let ptUTF8 = Array(partialText.utf8)
        let rwUTF8 = Array(rawTranscript.utf8)
        let cmUTF8 = Array(polishedCommitText.utf8)

        badgeLabel.withCString { badgeCStr in
            elapsedLabel.withCString { elapsedCStr in
                ptUTF8.withUnsafeBytes { ptRaw in
                    rwUTF8.withUnsafeBytes { rwRaw in
                        cmUTF8.withUnsafeBytes { cmRaw in
                            var input = VfIosTranscriptInput()
                            input.session_id = sessionId.rawValue
                            input.is_new_partial = isNewPartial
                            input.is_new_commit = isNewCommit
                            input.state_tag = phase.rawValue
                            input.trigger_mode = triggerMode.rawValue
                            input.signal_tag = signalTag
                            input.context_badge_tag = contextProfile.rawValue
                            input.undo_stage = undoStage.rawValue
                            input.replace_selection = replaceSelection
                            input.secure_lock = secureLock
                            input.notice_code = notice.rawValue
                            input.badge_label = badgeCStr
                            input.elapsed_label = elapsedCStr
                            input.partial_utf8 = ptRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                            input.partial_len = ptRaw.count
                            input.raw_transcript_utf8 = rwRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                            input.raw_transcript_len = rwRaw.count
                            input.polished_commit_utf8 = cmRaw.baseAddress?.assumingMemoryBound(to: CChar.self)
                            input.polished_commit_len = cmRaw.count
                            _ = vf_ios_shm_write_transcript(&mapping.raw, &input, nil, nil)
                        }
                    }
                }
            }
        }
        if notifyDarwin {
            postDarwinNotification(channel: isNewCommit ? .commit : .partial)
        }
    }

    public func readTranscript(maxRetries: UInt32 = 64) throws(SharedRingError) -> SeqLockReadResult<SharedTranscriptSnapshot> {
        var slot = VfIosTranscriptSlot()
        let rc = vf_ios_shm_read_transcript(&mapping.raw, &slot, maxRetries)
        if rc == VF_IOS_SHM_BUSY.rawValue {
            return .busy
        }
        guard rc == VF_IOS_SHM_OK.rawValue else {
            logger.error("Transcript SeqLock integrity error code=\(rc, privacy: .public)")
            throw .corruptPayload(status: rc)
        }

        let badge = withUnsafeBytes(of: &slot.badge_label) { Self.decodeCStringSlice($0) }
        let elapsed = withUnsafeBytes(of: &slot.elapsed_label) { Self.decodeCStringSlice($0) }
        let partialLen = Int(slot.partial_len)
        let rawLen = Int(slot.raw_transcript_len)
        let polishedLen = Int(slot.polished_commit_len)
        let (partial, rawText, polished) = withUnsafePointer(to: slot) { ptr in
            (
                Self.decodeUTF8Pointer(
                    vf_ios_transcript_partial_ptr(ptr),
                    byteCount: partialLen,
                    maxCapacity: Int(VF_IOS_PARTIAL_UTF8_CAP)
                ),
                Self.decodeUTF8Pointer(
                    vf_ios_transcript_raw_ptr(ptr),
                    byteCount: rawLen,
                    maxCapacity: Int(VF_IOS_RAW_UTF8_CAP)
                ),
                Self.decodeUTF8Pointer(
                    vf_ios_transcript_polished_ptr(ptr),
                    byteCount: polishedLen,
                    maxCapacity: Int(VF_IOS_POLISHED_UTF8_CAP)
                )
            )
        }

        return .value(
            SharedTranscriptSnapshot(
                sessionId: IpcSessionId(rawValue: slot.session_id),
                commitGen: slot.commit_gen,
                partialGen: slot.partial_gen,
                phase: SharedSessionPhase(ffiTag: slot.state_tag),
                triggerMode: SharedTriggerMode(ffiTag: slot.trigger_mode),
                signalTag: slot.signal_tag,
                contextProfile: SharedContextProfile(ffiTag: slot.context_badge_tag),
                undoStage: SharedUndoStage(rawValue: slot.undo_stage) ?? .none,
                replaceSelection: slot.replace_selection != 0,
                secureLock: slot.secure_lock != 0,
                notice: SharedNoticeKind(rawValue: slot.notice_code) ?? .none,
                badgeLabel: badge,
                elapsedLabel: elapsed,
                partialText: partial,
                rawTranscript: rawText,
                polishedCommitText: polished
            )
        )
    }

    public func pushPreRollPCM(_ samples: [Float], routeKind: UInt32, nowNs: UInt64 = vf_ios_monotonic_ns()) {
        samples.withUnsafeBufferPointer { buf in
            _ = vf_ios_shm_push_preroll_pcm(&mapping.raw, buf.baseAddress, buf.count, routeKind, nowNs)
        }
    }

    public func readPreRollPCM(sampleCount: Int = Int(VF_IOS_PCM_PREROLL_SAMPLES_300MS)) -> [Float] {
        guard sampleCount > 0 else { return [] }
        var out = Array(repeating: Float(0), count: sampleCount)
        let got = out.withUnsafeMutableBufferPointer { buf in
            vf_ios_shm_read_preroll_pcm(&mapping.raw, buf.baseAddress, buf.count)
        }
        if got < out.count {
            out.removeLast(out.count - got)
        }
        return out
    }

    @discardableResult
    public func pushLexiconObservation(
        isSecureField: Bool,
        original: String,
        corrected: String
    ) -> Bool {
        let origBytes = Array(original.utf8)
        let corrBytes = Array(corrected.utf8)
        let rc = origBytes.withUnsafeBytes { origRaw in
            corrBytes.withUnsafeBytes { corrRaw in
                vf_ios_shm_push_lexicon_edit(
                    &mapping.raw,
                    isSecureField,
                    origRaw.baseAddress?.assumingMemoryBound(to: CChar.self),
                    origRaw.count,
                    corrRaw.baseAddress?.assumingMemoryBound(to: CChar.self),
                    corrRaw.count
                )
            }
        }
        if rc == 1 {
            logger.debug("Queued implicit lexicon observation orig=\(original, privacy: .private) corr=\(corrected, privacy: .private)")
        }
        return rc == 1
    }

    public func drainLexiconObservations() -> [LearnedLexiconObservation] {
        var drained: [LearnedLexiconObservation] = []
        var entry = VfIosLexiconEntrySlot()
        while vf_ios_shm_pop_lexicon_edit(&mapping.raw, &entry) == 1 {
            let orig = withUnsafeBytes(of: &entry.original_utf8) {
                Self.decodeUTF8Slice($0, byteCount: Int(entry.original_len))
            }
            let corr = withUnsafeBytes(of: &entry.corrected_utf8) {
                Self.decodeUTF8Slice($0, byteCount: Int(entry.corrected_len))
            }
            drained.append(LearnedLexiconObservation(seq: entry.seq, original: orig, corrected: corr))
        }
        return drained
    }

    public func recordExtensionDirtyBytes(_ bytes: UInt64) {
        vf_ios_shm_record_extension_dirty_bytes(&mapping.raw, bytes)
    }

    public func readExtensionDirtyBytes() -> UInt64 {
        vf_ios_shm_read_extension_dirty_bytes(&mapping.raw)
    }

    public func postDarwinNotification(channel: DarwinIpcChannel) {
        channel.rawValue.withCString { cName in
            vf_ios_shm_post_notification(&mapping.raw, cName)
        }
    }

    private static func decodeUTF8Pointer(
        _ ptr: UnsafePointer<CChar>?,
        byteCount: Int,
        maxCapacity: Int
    ) -> String {
        let clamped = min(max(byteCount, 0), maxCapacity)
        guard let ptr, clamped > 0 else { return "" }
        let raw = UnsafeRawBufferPointer(start: ptr, count: clamped)
        return String(decoding: raw, as: UTF8.self)
    }

    private static func decodeUTF8Slice(_ raw: UnsafeRawBufferPointer, byteCount: Int) -> String {
        let clamped = min(max(byteCount, 0), raw.count)
        guard clamped > 0 else { return "" }
        let prefix = UnsafeRawBufferPointer(rebasing: raw[0..<clamped])
        return String(decoding: prefix, as: UTF8.self)
    }

    private static func decodeCStringSlice(_ raw: UnsafeRawBufferPointer) -> String {
        let end = raw.firstIndex(of: 0) ?? raw.count
        guard end > 0 else { return "" }
        return String(decoding: UnsafeRawBufferPointer(rebasing: raw[0..<end]), as: UTF8.self)
    }
}

/// Typed Darwin Notification channels (`< 0.2 ms` kernel wakeup via `CFNotificationCenterGetDarwinNotifyCenter`).
public enum DarwinIpcChannel: String, Sendable, CaseIterable {
    case command = "com.voxflow.ipc.cmd"
    case partial = "com.voxflow.ipc.partial"
    case commit = "com.voxflow.ipc.commit"
    case heartbeat = "com.voxflow.ipc.heartbeat"
}

/// Cross-process Darwin Notification observer routing `< 0.2 ms` kernel wakeups without `userInfo` boxing.
public final class DarwinNotificationObserver: @unchecked Sendable {
    private let channel: DarwinIpcChannel
    private let onWake: @Sendable () -> Void

    public init(channel: DarwinIpcChannel, onWake: @escaping @Sendable () -> Void) {
        self.channel = channel
        self.onWake = onWake
        registerCenterObserver()
    }

    deinit {
        unregisterCenterObserver()
    }

    fileprivate func fire() {
        onWake()
    }

    private func registerCenterObserver() {
        #if os(iOS) || os(macOS)
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        let observerPtr = Unmanaged.passUnretained(self).toOpaque()
        let callback: CFNotificationCallback = { _, observer, _, _, _ in
            guard let observer else { return }
            let instance = Unmanaged<DarwinNotificationObserver>.fromOpaque(observer).takeUnretainedValue()
            instance.fire()
        }
        CFNotificationCenterAddObserver(
            center,
            observerPtr,
            callback,
            channel.rawValue as CFString,
            nil,
            .deliverImmediately
        )
        #endif
    }

    private func unregisterCenterObserver() {
        #if os(iOS) || os(macOS)
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        let observerPtr = Unmanaged.passUnretained(self).toOpaque()
        CFNotificationCenterRemoveObserver(
            center,
            observerPtr,
            CFNotificationName(channel.rawValue as CFString),
            nil
        )
        #endif
    }
}

/// Canonical Apple design tokens synchronized with `ui/tokens/apple-tokens.json`.
public enum AppleDesignTokens {
    public static let voiceBarHeightPt: Double = 44.0
    public static let swipeLockThresholdPt: Double = 28.0
    public static let compactWidthThresholdPt: Double = 340.0
    public static let keyGridVerticalShiftPt: Double = 0.0
    public static let mobileInputMinFontPt: Double = 16.0
    public static let hudFontPt: Double = 14.0
    public static let microFontPt: Double = 11.0
    public static let titleFontPt: Double = 22.0
    public static let scaleEnterFrom: Double = 0.96
    public static let scalePressActive: Double = 0.97
    public static let polishBlurRadiusPt: Double = 1.5
    public static let polishCrossfadeSeconds: Double = 0.11

    public static let defaultSpringDamping: Double = 1.0
    public static let defaultSpringResponse: Double = 0.32
    public static let gestureSpringDamping: Double = 0.82
    public static let gestureSpringResponse: Double = 0.35
    public static let dynamicIslandSpringDamping: Double = 0.85
    public static let dynamicIslandSpringResponse: Double = 0.35
    public static let waveformBarStiffness: Double = 380.0
    public static let waveformBarDamping: Double = 28.0

    public struct RGBA: Sendable, Equatable {
        public let r: Double
        public let g: Double
        public let b: Double
        public let a: Double

        public init(r: Double, g: Double, b: Double, a: Double) {
            self.r = r
            self.g = g
            self.b = b
            self.a = a
        }
    }

    public static let lightSurfaceHud = RGBA(r: 0.9742, g: 0.9714, b: 0.9658, a: 0.78)
    public static let lightSurfaceHudReducedTransparency = RGBA(r: 0.9648, g: 0.9616, b: 0.9552, a: 1.0)
    public static let lightSurfaceCompanion = RGBA(r: 0.9830, g: 0.9810, b: 0.9770, a: 1.0)
    public static let lightSurfaceCard = RGBA(r: 1.0, g: 1.0, b: 1.0, a: 1.0)
    public static let lightBorderHairline = RGBA(r: 0.1080, g: 0.1160, b: 0.1320, a: 0.09)
    public static let lightInkPrimary = RGBA(r: 0.0946, g: 0.1049, b: 0.1254, a: 1.0)
    public static let lightInkSecondary = RGBA(r: 0.2160, g: 0.2320, b: 0.2640, a: 0.72)
    public static let lightSignalRec = RGBA(r: 0.9280, g: 0.2728, b: 0.1720, a: 1.0)
    public static let lightSignalLocked = RGBA(r: 0.9500, g: 0.5600, b: 0.0500, a: 1.0)
    public static let lightSignalPolish = RGBA(r: 0.0968, g: 0.5773, b: 0.7832, a: 1.0)
    public static let lightSignalOk = RGBA(r: 0.1444, g: 0.6156, b: 0.3957, a: 1.0)

    public static let darkSurfaceHud = RGBA(r: 0.0968, g: 0.1056, b: 0.1232, a: 0.76)
    public static let darkSurfaceHudReducedTransparency = RGBA(r: 0.1056, g: 0.1152, b: 0.1344, a: 1.0)
    public static let darkSurfaceCompanion = RGBA(r: 0.0783, g: 0.0861, b: 0.1017, a: 1.0)
    public static let darkSurfaceCard = RGBA(r: 0.1144, g: 0.1248, b: 0.1456, a: 1.0)
    public static let darkBorderHairline = RGBA(r: 1.0, g: 1.0, b: 1.0, a: 0.12)
    public static let darkInkPrimary = RGBA(r: 0.9560, g: 0.9520, b: 0.9440, a: 1.0)
    public static let darkInkSecondary = RGBA(r: 0.8344, g: 0.8248, b: 0.8056, a: 0.74)
    public static let darkSignalRec = RGBA(r: 0.9600, g: 0.3360, b: 0.2400, a: 1.0)
    public static let darkSignalLocked = RGBA(r: 0.9736, g: 0.6427, b: 0.1464, a: 1.0)
    public static let darkSignalPolish = RGBA(r: 0.2188, g: 0.7245, b: 0.9412, a: 1.0)
    public static let darkSignalOk = RGBA(r: 0.1632, g: 0.7968, b: 0.5011, a: 1.0)
}

/// Fluid gesture physics from Apple WWDC Designing Fluid Interfaces (`apple-design` §5, §6, §9).
public enum FluidPhysics {
    public static let rubberBandConstant: Double = 0.55
    public static let scrollDecelerationRate: Double = 0.998
    public static let momentumDeleteVelocityThresholdPtPerMs: Double = 0.11

    /// Progressive boundary resistance `rubberband(delta, dim, 0.55)`.
    public static func rubberband(
        delta: Double,
        dimension: Double,
        constant: Double = rubberBandConstant
    ) -> Double {
        guard dimension > 0 else { return 0 }
        return (delta * dimension * constant) / (dimension + constant * abs(delta))
    }

    /// Exponential decay momentum endpoint `x0 + (v0_pt_per_s / 1000) * d / (1 - d)` (`d = 0.998`).
    public static func projectEndpoint(
        position: Double,
        velocityPtPerMs: Double,
        decelerationRate: Double = scrollDecelerationRate
    ) -> Double {
        let clampedRate = min(max(decelerationRate, 0.90), 0.9999)
        return position + velocityPtPerMs * (clampedRate / (1.0 - clampedRate))
    }

    /// Evaluates leftward momentum swipe-to-delete (`velocity > 0.11 pt/ms` + projected landing).
    public static func shouldCommitSwipeToDelete(
        translationX: Double,
        velocityXPtPerMs: Double,
        commitDistancePt: Double = 72.0
    ) -> Bool {
        let projectedX = projectEndpoint(position: translationX, velocityPtPerMs: velocityXPtPerMs)
        let fastLeftFlick = velocityXPtPerMs < -momentumDeleteVelocityThresholdPtPerMs
        if fastLeftFlick && projectedX <= -commitDistancePt * 0.5 {
            return true
        }
        return projectedX <= -commitDistancePt
    }
}

/// Shared `ActivityKit` payload used by `VoxFlowApp`, `VoxFlowKeyboardExtension`, and `VoxFlowLiveActivityWidget`.
public struct VoxFlowLiveActivityState: Codable, Hashable, Sendable {
    public var sessionId: IpcSessionId
    public var phase: SharedSessionPhase
    public var triggerMode: SharedTriggerMode
    public var contextProfile: SharedContextProfile
    public var isMicMuted: Bool
    public var elapsedSeconds: Int
    public var bars: NineBarVector

    public init(
        sessionId: IpcSessionId = .none,
        phase: SharedSessionPhase = .idle,
        triggerMode: SharedTriggerMode = .pushToTalk,
        contextProfile: SharedContextProfile = .proseDocument,
        isMicMuted: Bool = false,
        elapsedSeconds: Int = 0,
        bars: NineBarVector = .idleFloor
    ) {
        self.sessionId = sessionId
        self.phase = phase
        self.triggerMode = triggerMode
        self.contextProfile = contextProfile
        self.isMicMuted = isMicMuted
        self.elapsedSeconds = elapsedSeconds
        self.bars = bars
    }

    public var isCapturingSpeech: Bool {
        !isMicMuted && phase == .capturing
    }

    public var formattedElapsed: String {
        let mins = max(elapsedSeconds, 0) / 60
        let secs = max(elapsedSeconds, 0) % 60
        return String(format: "%d:%02d", mins, secs)
    }
}

#if canImport(ActivityKit)
/// `ActivityKit` Dynamic Island and Lock Screen Live Activity contract for warm background voice sessions.
public struct VoxFlowActivityAttributes: ActivityAttributes, Sendable {
    public typealias ContentState = VoxFlowLiveActivityState

    public let launchedFromHostBundleId: String

    public init(launchedFromHostBundleId: String = "com.voxflow.ios") {
        self.launchedFromHostBundleId = launchedFromHostBundleId
    }
}
#endif
