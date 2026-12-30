import CoreMLANEBridge
import Foundation
import VoxFlowFFI

/// Branded session generation identifier matching `SessionId(u64)` in `voxflow-types`.
public struct VoxSessionID: Sendable, Hashable, Codable, CustomStringConvertible {
    public let rawValue: UInt64

    public init(_ rawValue: UInt64) {
        self.rawValue = rawValue
    }

    public var isInactive: Bool {
        rawValue == 0
    }

    public var description: String {
        "Session(\(rawValue))"
    }
}

/// Branded monotonic timestamp in milliseconds (`Millis(u64)`).
public struct MonotonicMillis: Sendable, Hashable, Comparable, Codable {
    public let rawValue: UInt64

    public init(_ rawValue: UInt64) {
        self.rawValue = rawValue
    }

    public static func now() -> MonotonicMillis {
        let nanos = DispatchTime.now().uptimeNanoseconds
        return MonotonicMillis(nanos / 1_000_000)
    }

    public static func < (lhs: MonotonicMillis, rhs: MonotonicMillis) -> Bool {
        lhs.rawValue < rhs.rawValue
    }
}

/// Branded PCM sample rate in Hz (`SampleRateHz`).
public struct SampleRateHz: Sendable, Hashable, Codable {
    public static let nominal16kHz = SampleRateHz(16_000)
    public let rawValue: UInt32

    public init(_ rawValue: UInt32) {
        self.rawValue = max(1, rawValue)
    }
}

/// Branded logarithmic signal level in decibels full-scale (`Decibels`).
public struct DecibelsFS: Sendable, Hashable, Codable {
    public let rawValue: Float

    public init(_ rawValue: Float) {
        self.rawValue = rawValue
    }
}

/// Exhaustive Swift mirror of `enum VfStatusCode` in `include/voxflow.h`.
public enum VoxFFIStatus: Int32, Error, Sendable, Equatable {
    case ok = 0
    case invalidValue = -1
    case hardwareProbe = -2
    case modelLoad = -3
    case inference = -4
    case audioStream = -5
    case contextUnavailable = -6
    case injectionRejected = -7
    case lexiconStore = -8
    case cancelled = -9
    case bufferTooSmall = -10
    case panic = -99
}

/// Error carrying both the negative FFI status code and the thread-local Rust error description.
public struct VoxCoreFFIError: Error, Sendable, Equatable, LocalizedError {
    public let status: VoxFFIStatus
    public let rawCode: Int32
    public let detail: String

    public init(rawCode: Int32, detail: String) {
        self.status = VoxFFIStatus(rawValue: rawCode) ?? .invalidValue
        self.rawCode = rawCode
        self.detail = detail
    }

    public var errorDescription: String? {
        "VoxFlowFFI(\(rawCode)): \(detail)"
    }
}

/// Exhaustive `VoxSessionState` discriminant matching `enum VfSessionStateTag` in `include/voxflow.h`.
public enum VoxSessionStateTag: UInt32, Sendable, Equatable, CaseIterable, Codable {
    case idle = 0
    case capturing = 1
    case polishing = 2
    case injecting = 3
    case committedWatch = 4
    case notice = 5

    public var displayTitle: String {
        switch self {
        case .idle:
            return "Idle"
        case .capturing:
            return "Capturing"
        case .polishing:
            return "Polishing"
        case .injecting:
            return "Injecting"
        case .committedWatch:
            return "Committed Watch"
        case .notice:
            return "Notice"
        }
    }
}

/// Single-trigger activation mode discriminant matching `enum VfTriggerModeTag`.
public enum VoxTriggerModeTag: UInt32, Sendable, Equatable, CaseIterable, Codable {
    case pushToTalk = 0
    case toggleToTalk = 1
    case handsFreeLocked = 2

    public var displayTitle: String {
        switch self {
        case .pushToTalk:
            return "Push-to-Talk"
        case .toggleToTalk:
            return "Toggle-to-Talk"
        case .handsFreeLocked:
            return "Hands-Free Locked"
        }
    }
}

/// Active application context classification matching `enum VfContextProfileTag`.
public enum VoxContextProfileTag: UInt32, Sendable, Equatable, CaseIterable, Codable {
    case proseDocument = 0
    case codeIde = 1
    case terminalCli = 2
    case chatMessaging = 3
    case email = 4
    case selectedTextCommand = 5

    public var aneProfile: ANEPolishProfile {
        ANEPolishProfile(rawValue: rawValue) ?? .proseDocument
    }

    public var displayTitle: String {
        switch self {
        case .proseDocument:
            return "Prose Document"
        case .codeIde:
            return "Code IDE"
        case .terminalCli:
            return "Terminal CLI"
        case .chatMessaging:
            return "Chat Messaging"
        case .email:
            return "Email"
        case .selectedTextCommand:
            return "Selected Text Command"
        }
    }
}

/// Chinese script lock variant matching `enum VfChineseScriptTag`.
public enum VoxChineseScriptTag: UInt32, Sendable, Equatable, CaseIterable {
    case auto = 0
    case simplified = 1
    case traditionalTW = 2
    case traditionalHK = 3
}

/// Canonical floating capsule geometry matching `enum VfHudGeometryTag` (`176x40`, `212x40`, `380x88`).
public enum VoxHudGeometryTag: UInt32, Sendable, Equatable, CaseIterable {
    case compact176x40 = 0
    case latched212x40 = 1
    case ghost380x88 = 2
}

/// Semantic HUD signal indicator matching `enum VfHudSignalTag`.
public enum VoxHudSignalTag: UInt32, Sendable, Equatable, CaseIterable {
    case hidden = 0
    case recordingVermilion = 1
    case latchedAmber = 2
    case polishingCerulean = 3
    case readyJade = 4
    case alertAmber = 5
}

/// Value-type active editor & caret context supplied at `triggerDown`.
public struct EditorContextSnapshot: Sendable, Equatable {
    public var profile: VoxContextProfileTag
    public var chineseScript: VoxChineseScriptTag
    public var appName: String
    public var appBundleID: String
    public var windowTitle: String
    public var localeIdentifier: String
    public var languageHint: String?
    public var cursorBefore: String
    public var cursorAfter: String
    public var selectedText: String?
    public var screenContext: String?
    public var isSecureField: Bool
    public var supportsInlinePreedit: Bool
    public var caretScreenRect: CGRect?

    public init(
        profile: VoxContextProfileTag = .proseDocument,
        chineseScript: VoxChineseScriptTag = .auto,
        appName: String = "",
        appBundleID: String = "",
        windowTitle: String = "",
        localeIdentifier: String = Locale.current.identifier,
        languageHint: String? = nil,
        cursorBefore: String = "",
        cursorAfter: String = "",
        selectedText: String? = nil,
        screenContext: String? = nil,
        isSecureField: Bool = false,
        supportsInlinePreedit: Bool = true,
        caretScreenRect: CGRect? = nil
    ) {
        self.profile = profile
        self.chineseScript = chineseScript
        self.appName = appName
        self.appBundleID = appBundleID
        self.windowTitle = windowTitle
        self.localeIdentifier = localeIdentifier
        self.languageHint = languageHint
        self.cursorBefore = cursorBefore
        self.cursorAfter = cursorAfter
        self.selectedText = selectedText
        self.screenContext = screenContext
        self.isSecureField = isSecureField
        self.supportsInlinePreedit = supportsInlinePreedit
        self.caretScreenRect = caretScreenRect
    }
}

/// Value-type projection of `VfHudSnapshot` safe to pass across Swift concurrency domains.
public struct HudCapsuleSnapshot: Sendable, Equatable {
    public static let idle = HudCapsuleSnapshot(
        visible: false,
        canTakeFocus: false,
        secureLock: false,
        ghostHasTopFade: false,
        state: .idle,
        triggerMode: .pushToTalk,
        geometry: .compact176x40,
        signal: .hidden,
        contextBadge: .proseDocument,
        widthPt: 176,
        heightPt: 40,
        cornerRadiusPt: 20,
        ghostVisualLines: 0,
        sessionID: VoxSessionID(0),
        elapsed: MonotonicMillis(0),
        rmsDBFS: DecibelsFS(-96.0),
        bars: Array(repeating: 0.0, count: 9),
        elapsedLabel: "0:00",
        badgeLabel: "Prose",
        ghostText: ""
    )

    public let visible: Bool
    public let canTakeFocus: Bool
    public let secureLock: Bool
    public let ghostHasTopFade: Bool
    public let state: VoxSessionStateTag
    public let triggerMode: VoxTriggerModeTag
    public let geometry: VoxHudGeometryTag
    public let signal: VoxHudSignalTag
    public let contextBadge: VoxContextProfileTag
    public let widthPt: UInt16
    public let heightPt: UInt16
    public let cornerRadiusPt: UInt16
    public let ghostVisualLines: UInt16
    public let sessionID: VoxSessionID
    public let elapsed: MonotonicMillis
    public let rmsDBFS: DecibelsFS
    public let bars: [Float]
    public let elapsedLabel: String
    public let badgeLabel: String
    public let ghostText: String

    public init(
        visible: Bool,
        canTakeFocus: Bool,
        secureLock: Bool,
        ghostHasTopFade: Bool,
        state: VoxSessionStateTag,
        triggerMode: VoxTriggerModeTag,
        geometry: VoxHudGeometryTag,
        signal: VoxHudSignalTag,
        contextBadge: VoxContextProfileTag,
        widthPt: UInt16,
        heightPt: UInt16,
        cornerRadiusPt: UInt16,
        ghostVisualLines: UInt16,
        sessionID: VoxSessionID,
        elapsed: MonotonicMillis,
        rmsDBFS: DecibelsFS,
        bars: [Float],
        elapsedLabel: String,
        badgeLabel: String,
        ghostText: String
    ) {
        self.visible = visible
        self.canTakeFocus = false
        self.secureLock = secureLock
        self.ghostHasTopFade = ghostHasTopFade
        self.state = state
        self.triggerMode = triggerMode
        self.geometry = geometry
        self.signal = signal
        self.contextBadge = contextBadge
        self.widthPt = widthPt
        self.heightPt = heightPt
        self.cornerRadiusPt = cornerRadiusPt
        self.ghostVisualLines = ghostVisualLines
        self.sessionID = sessionID
        self.elapsed = elapsed
        self.rmsDBFS = rmsDBFS
        self.bars = bars.count == 9 ? bars : Array(bars.prefix(9)) + Array(repeating: 0.0, count: max(0, 9 - bars.count))
        self.elapsedLabel = elapsedLabel
        self.badgeLabel = badgeLabel
        self.ghostText = ghostText
    }

    /// Parses an immutable `VfHudSnapshot` emitted across the C99 boundary.
    public init(cSnapshot: VfHudSnapshot) {
        let extractedBars: [Float] = withUnsafeBytes(of: cSnapshot.bars) { rawBuf in
            let floats = rawBuf.bindMemory(to: Float.self)
            return (0..<min(9, floats.count)).map { min(1.0, max(0.0, floats[$0])) }
        }
        let elapsedStr = Self.decodeFixedCString(tuple: cSnapshot.elapsed_label)
        let badgeStr = Self.decodeFixedCString(tuple: cSnapshot.badge_label)
        let ghostStr = Self.decodeFixedCString(tuple: cSnapshot.ghost_utf8, maxBytes: cSnapshot.ghost_utf8_len)

        self.init(
            visible: cSnapshot.visible,
            canTakeFocus: false,
            secureLock: cSnapshot.secure_lock,
            ghostHasTopFade: cSnapshot.ghost_has_top_fade,
            state: VoxSessionStateTag(rawValue: cSnapshot.state_tag) ?? .idle,
            triggerMode: VoxTriggerModeTag(rawValue: cSnapshot.trigger_mode) ?? .pushToTalk,
            geometry: VoxHudGeometryTag(rawValue: cSnapshot.geometry_tag) ?? .compact176x40,
            signal: VoxHudSignalTag(rawValue: cSnapshot.signal_tag) ?? .hidden,
            contextBadge: VoxContextProfileTag(rawValue: cSnapshot.context_badge_tag) ?? .proseDocument,
            widthPt: cSnapshot.width_pt,
            heightPt: cSnapshot.height_pt,
            cornerRadiusPt: cSnapshot.corner_radius_pt,
            ghostVisualLines: cSnapshot.ghost_visual_lines,
            sessionID: VoxSessionID(cSnapshot.session_id),
            elapsed: MonotonicMillis(cSnapshot.elapsed_ms),
            rmsDBFS: DecibelsFS(cSnapshot.rms_dbfs),
            bars: extractedBars,
            elapsedLabel: elapsedStr.isEmpty ? "0:00" : elapsedStr,
            badgeLabel: badgeStr,
            ghostText: ghostStr
        )
    }

    /// Slices the rolling ghost transcript tail safely on Swift `Character` (extended grapheme cluster) boundaries.
    public func tailPinnedGhostText(maxGraphemes: Int = 140) -> String {
        guard ghostText.count > maxGraphemes, maxGraphemes > 0 else {
            return ghostText
        }
        return String(ghostText.suffix(maxGraphemes))
    }

    private static func decodeFixedCString<T>(tuple: T, maxBytes: Int? = nil) -> String {
        withUnsafeBytes(of: tuple) { rawBuf in
            let limit = min(rawBuf.count, maxBytes ?? rawBuf.count)
            var count = 0
            while count < limit && rawBuf[count] != 0 {
                count += 1
            }
            guard count > 0 else { return "" }
            return String(decoding: rawBuf.prefix(count), as: UTF8.self)
        }
    }
}

/// Provenance of a personal dictionary term matching Rust `LexiconSource`.
public enum UserLexiconSource: String, Sendable, Equatable, Codable {
    case manualUser = "ManualUser"
    case implicitAutoLearned = "ImplicitAutoLearned"
    case activeScreenEphemeral = "ActiveScreenEphemeral"
}

/// Personal vocabulary entry matching Rust `LexiconEntry` JSON schema for `vf_session_set_hotwords_json`.
public struct UserLexiconEntry: Sendable, Equatable, Codable, Identifiable {
    public var id: String { canonical }
    public var canonical: String
    public var aliases: [String]
    public var phoneticKeys: [String]
    public var boostScore: Float
    public var observationCount: UInt32
    public var source: UserLexiconSource

    enum CodingKeys: String, CodingKey {
        case canonical
        case aliases
        case phoneticKeys = "phonetic_keys"
        case boostScore = "boost_score"
        case observationCount = "observation_count"
        case source
    }

    public init(
        canonical: String,
        aliases: [String] = [],
        phoneticKeys: [String] = [],
        boostScore: Float = 3.5,
        observationCount: UInt32 = 1,
        source: UserLexiconSource = .manualUser
    ) {
        self.canonical = canonical
        self.aliases = aliases
        self.phoneticKeys = phoneticKeys
        self.boostScore = boostScore
        self.observationCount = observationCount
        self.source = source
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.canonical = try container.decode(String.self, forKey: .canonical)
        self.aliases = try container.decodeIfPresent([String].self, forKey: .aliases) ?? []
        self.phoneticKeys = try container.decodeIfPresent([String].self, forKey: .phoneticKeys) ?? []
        self.boostScore = try container.decodeIfPresent(Float.self, forKey: .boostScore) ?? 3.5
        self.observationCount = try container.decodeIfPresent(UInt32.self, forKey: .observationCount) ?? 1
        self.source = try container.decodeIfPresent(UserLexiconSource.self, forKey: .source) ?? .manualUser
    }
}

/// Decoded post-commit user edit observation emitted by `vf_session_pop_observation_json`.
public struct CommitEditObservationRecord: Sendable, Equatable, Codable {
    public let committedText: String
    public let observedText: String

    enum CodingKeys: String, CodingKey {
        case committedText = "committed_text"
        case observedText = "edited_text"
    }

    public init(committedText: String, observedText: String) {
        self.committedText = committedText
        self.observedText = observedText
    }
}

/// Runtime ASR recognizer selection matching `enum VfAsrModelTag` (`0..=6`) in `include/voxflow.h`.
public enum DebugASRModelChoice: UInt32, Sendable, CaseIterable, Codable, Equatable {
    case auto = 0
    case coremlSenseVoiceANE = 1
    case ncnnSenseVoiceInt8 = 2
    case ncnnZipformerBilingual = 3
    case appleOnDeviceSpeech = 4
    case ncnnQwen3Asr0_6B = 5
    case ncnnQwen3Asr1_7B = 6

    /// Human-readable title displayed in Debug Inspector model selectors.
    public var title: String {
        switch self {
        case .auto:
            return "Auto · Platform Optimal"
        case .coremlSenseVoiceANE:
            return "CoreML ANE SenseVoiceSmall-INT8"
        case .ncnnSenseVoiceInt8:
            return "ncnn SenseVoiceSmall-INT8"
        case .ncnnZipformerBilingual:
            return "ncnn Streaming Zipformer Bilingual"
        case .appleOnDeviceSpeech:
            return "Apple On-Device Speech"
        case .ncnnQwen3Asr0_6B:
            return "ncnn · Qwen3-ASR-0.6B (Audio-LLM)"
        case .ncnnQwen3Asr1_7B:
            return "ncnn · Qwen3-ASR-1.7B (Audio-LLM)"
        }
    }

    /// Compact badge label for A/B comparison result rows.
    public var shortBadge: String {
        switch self {
        case .auto:
            return "AUTO ASR"
        case .coremlSenseVoiceANE:
            return "COREML ANE SV"
        case .ncnnSenseVoiceInt8:
            return "NCNN SV INT8"
        case .ncnnZipformerBilingual:
            return "NCNN ZIPFORMER"
        case .appleOnDeviceSpeech:
            return "APPLE SPEECH"
        case .ncnnQwen3Asr0_6B:
            return "NCNN QWEN3-ASR 0.6B"
        case .ncnnQwen3Asr1_7B:
            return "NCNN QWEN3-ASR 1.7B"
        }
    }

    /// Concrete execution description shown below the ASR selector.
    public var detailDescription: String {
        switch self {
        case .auto:
            return "Prefers CoreML ANE SenseVoiceSmall-INT8 on Apple Silicon, with automatic local ncnn SIMD and Apple Speech fallback."
        case .coremlSenseVoiceANE:
            return "Runs SenseVoicePreprocessor (FP32 CPU) and SenseVoiceSmall-INT8 directly on the Apple Neural Engine."
        case .ncnnSenseVoiceInt8:
            return "Runs multilingual SenseVoiceSmall-INT8 (ZH/EN/JA/KO/YUE) on CPU SIMD via Tencent ncnn."
        case .ncnnZipformerBilingual:
            return "Runs streaming bilingual (ZH/EN) Zipformer transducer on CPU SIMD via Tencent ncnn."
        case .appleOnDeviceSpeech:
            return "Runs macOS on-device SFSpeechRecognizer with zero network audio upload."
        case .ncnnQwen3Asr0_6B:
            return "Runs end-to-end multimodal Qwen3-ASR-0.6B-INT8 audio-LLM decoder on CPU SIMD via Tencent ncnn."
        case .ncnnQwen3Asr1_7B:
            return "Runs high-accuracy multimodal Qwen3-ASR-1.7B-INT8 audio-LLM decoder on CPU SIMD via Tencent ncnn."
        }
    }

    /// Relative `models/` subdirectory name for `ncnn`-backed ASR choices.
    public var ncnnBundleSubdirectory: String? {
        switch self {
        case .ncnnSenseVoiceInt8:
            return "sense-voice-int8"
        case .ncnnZipformerBilingual:
            return "streaming-zipformer-small"
        case .ncnnQwen3Asr0_6B:
            return "qwen3-asr-0.6b-int8"
        case .ncnnQwen3Asr1_7B:
            return "qwen3-asr-1.7b-int8"
        case .auto, .coremlSenseVoiceANE, .appleOnDeviceSpeech:
            return nil
        }
    }

    /// True when this choice executes through the base `voxflow-models-ncnn` archive (`sense-voice-int8` or `streaming-zipformer-small`).
    public var requiresNcnnModels: Bool {
        self == .ncnnSenseVoiceInt8 || self == .ncnnZipformerBilingual
    }

    /// True when this choice executes an end-to-end `Qwen3-ASR` audio-LLM (`0.6B` or `1.7B`).
    public var isQwen3AudioLLM: Bool {
        self == .ncnnQwen3Asr0_6B || self == .ncnnQwen3Asr1_7B
    }
}

/// Runtime Qwen neural polish execution mode matching `enum VfQwenModeTag` (`0..=3`) in `include/voxflow.h`.
public enum DebugQwenPolishMode: UInt32, Sendable, CaseIterable, Codable, Equatable {
    case auto = 0
    case forceOn = 1
    case offDeterministic = 2
    case bypassRaw = 3

    /// Human-readable title displayed in Debug Inspector polish controls.
    public var title: String {
        switch self {
        case .auto:
            return "Auto"
        case .forceOn:
            return "Force On"
        case .offDeterministic:
            return "Rule-Only"
        case .bypassRaw:
            return "Bypass Raw"
        }
    }

    /// Detailed title describing how post-ASR polish executes in this mode.
    public var detailedTitle: String {
        switch self {
        case .auto:
            return "Auto · Smart Router + Qwen SLM"
        case .forceOn:
            return "Force On · Always Run Qwen SLM"
        case .offDeterministic:
            return "Rule-Only · Deterministic FastPolish Only"
        case .bypassRaw:
            return "Bypass Raw · Unmodified ASR Output"
        }
    }

    /// Compact uppercase badge label for HUD and A/B comparison cards.
    public var shortBadge: String {
        switch self {
        case .auto:
            return "QWEN AUTO"
        case .forceOn:
            return "QWEN FORCE ON"
        case .offDeterministic:
            return "QWEN OFF"
        case .bypassRaw:
            return "BYPASS RAW"
        }
    }

    /// True when Qwen neural SLM rewriting is permitted (`auto` or `forceOn`).
    public var isQwenEnabled: Bool {
        self == .auto || self == .forceOn
    }
}

/// Runtime Qwen SLM backend and parameter scale selection matching `enum VfQwenBackendTag` (`0..=5`) in `include/voxflow.h`.
public enum DebugQwenBackendChoice: UInt32, Sendable, CaseIterable, Codable, Equatable {
    case auto = 0
    case coremlQwenANE = 1
    case ncnnQwenInt8 = 2
    case coremlQwen3_4B = 3
    case ncnnQwen35_2B = 4
    case ncnnQwen35_4B = 5

    /// Human-readable title displayed in the Qwen backend selector.
    public var title: String {
        switch self {
        case .auto:
            return "Auto · Platform Optimal"
        case .coremlQwenANE:
            return "CoreML ANE · Qwen3-0.6B-LUT6"
        case .ncnnQwenInt8:
            return "ncnn CPU · Qwen3-0.6B-INT8"
        case .coremlQwen3_4B:
            return "CoreML ANE · Qwen3-4B-LUT4 (Homophone Fix)"
        case .ncnnQwen35_2B:
            return "ncnn CPU · Qwen3.5-2B-INT8 (Homophone Fix)"
        case .ncnnQwen35_4B:
            return "ncnn CPU · Qwen3.5-4B-INT8 (Homophone Fix)"
        }
    }

    /// Compact badge label for A/B comparison cards.
    public var shortBadge: String {
        switch self {
        case .auto:
            return "AUTO ENGINE"
        case .coremlQwenANE:
            return "COREML ANE LUT6"
        case .ncnnQwenInt8:
            return "NCNN CPU INT8"
        case .coremlQwen3_4B:
            return "COREML QWEN3 4B"
        case .ncnnQwen35_2B:
            return "NCNN QWEN3.5 2B"
        case .ncnnQwen35_4B:
            return "NCNN QWEN3.5 4B"
        }
    }

    /// Relative `models/` subdirectory name for `ncnn`-backed Qwen SLM choices.
    public var ncnnBundleSubdirectory: String? {
        switch self {
        case .ncnnQwenInt8:
            return "qwen3-0.6b-int8"
        case .ncnnQwen35_2B:
            return "qwen3.5-2b-int8"
        case .ncnnQwen35_4B:
            return "qwen3.5-4b-int8"
        case .auto, .coremlQwenANE, .coremlQwen3_4B:
            return nil
        }
    }

    /// True when this SLM has `>= 2B` parameters capable of text-only ASR homophone correction.
    public var supportsHomophoneCorrection: Bool {
        self == .coremlQwen3_4B || self == .ncnnQwen35_2B || self == .ncnnQwen35_4B
    }

    /// True when this choice requires `qwen3-0.6b-int8` from the base `voxflow-models-ncnn` archive.
    public var requiresNcnnModels: Bool {
        self == .ncnnQwenInt8
    }
}

/// Post-ASR polish tier discriminant matching `enum VfPolishTierTag` (`0..=3`) in `include/voxflow.h`.
public enum DebugPolishTierTag: UInt32, Sendable, CaseIterable, Codable, Equatable {
    case bypass = 0
    case tier1Deterministic = 1
    case tier2EditTagger = 2
    case tier3SLM = 3

    /// Human-readable tier description for Debug Inspector diagnostics.
    public var title: String {
        switch self {
        case .bypass:
            return "Bypass Raw"
        case .tier1Deterministic:
            return "Tier-1 Deterministic FastPolish"
        case .tier2EditTagger:
            return "Tier-2 Neural Edit Tagger"
        case .tier3SLM:
            return "Tier-3 Qwen3-0.6B SLM"
        }
    }
}

/// Value-type projection of `VfBeanDebugStats` carrying live Anker Bean (`D3200`) Opus and RMS telemetry.
public struct BeanDebugStatsSnapshot: Sendable, Equatable {
    public static let empty = BeanDebugStatsSnapshot(
        activeFileID: nil,
        lastSequence: nil,
        opusPacketsDecoded: 0,
        opusCorruptPackets: 0,
        rawRmsDbfs: -96.0,
        conditionedRmsDbfs: -96.0,
        bufferedRawSamples: 0
    )

    public let activeFileID: UInt32?
    public let lastSequence: UInt32?
    public let opusPacketsDecoded: UInt64
    public let opusCorruptPackets: UInt32
    public let rawRmsDbfs: Float
    public let conditionedRmsDbfs: Float
    public let bufferedRawSamples: Int

    public init(
        activeFileID: UInt32?,
        lastSequence: UInt32?,
        opusPacketsDecoded: UInt64,
        opusCorruptPackets: UInt32,
        rawRmsDbfs: Float,
        conditionedRmsDbfs: Float,
        bufferedRawSamples: Int
    ) {
        self.activeFileID = activeFileID
        self.lastSequence = lastSequence
        self.opusPacketsDecoded = opusPacketsDecoded
        self.opusCorruptPackets = opusCorruptPackets
        self.rawRmsDbfs = rawRmsDbfs
        self.conditionedRmsDbfs = conditionedRmsDbfs
        self.bufferedRawSamples = max(0, bufferedRawSamples)
    }

    /// Parses an immutable `VfBeanDebugStats` struct returned across the C99 FFI boundary.
    public init(cStats: VfBeanDebugStats) {
        self.init(
            activeFileID: cStats.has_active_file ? cStats.active_file_id : nil,
            lastSequence: cStats.has_last_sequence ? cStats.last_sequence : nil,
            opusPacketsDecoded: cStats.opus_packets_decoded,
            opusCorruptPackets: cStats.opus_corrupt_packets,
            rawRmsDbfs: cStats.raw_rms_dbfs,
            conditionedRmsDbfs: cStats.conditioned_rms_dbfs,
            bufferedRawSamples: Int(cStats.buffered_raw_samples)
        )
    }
}
