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
public enum VoxSessionStateTag: UInt32, Sendable, Equatable, CaseIterable {
    case idle = 0
    case capturing = 1
    case polishing = 2
    case injecting = 3
    case committedWatch = 4
    case notice = 5
}

/// Single-trigger activation mode discriminant matching `enum VfTriggerModeTag`.
public enum VoxTriggerModeTag: UInt32, Sendable, Equatable, CaseIterable {
    case pushToTalk = 0
    case toggleToTalk = 1
    case handsFreeLocked = 2
}

/// Active application context classification matching `enum VfContextProfileTag`.
public enum VoxContextProfileTag: UInt32, Sendable, Equatable, CaseIterable {
    case proseDocument = 0
    case codeIde = 1
    case terminalCli = 2
    case chatMessaging = 3
    case email = 4
    case selectedTextCommand = 5

    public var aneProfile: ANEPolishProfile {
        ANEPolishProfile(rawValue: rawValue) ?? .proseDocument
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
