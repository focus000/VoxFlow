import Foundation
import VoxFlowSharedIPC

/// Fixed geometry contract guaranteeing `0.0pt` vertical key-grid shift across all voice states.
public nonisolated struct KeyboardGeometry: Sendable, Equatable {
    public let containerWidthPt: Double
    public let voiceBarHeightPt: Double
    public let keyGridOriginYPt: Double
    public let keyGridHeightPt: Double
    public let layoutDensity: LayoutDensity

    public nonisolated enum LayoutDensity: Sendable, Equatable {
        case standard
        case compact320
    }

    public init(containerWidthPt: Double, isLandscape: Bool = false) {
        self.containerWidthPt = containerWidthPt
        self.voiceBarHeightPt = AppleDesignTokens.voiceBarHeightPt
        self.keyGridOriginYPt = AppleDesignTokens.voiceBarHeightPt + AppleDesignTokens.keyGridVerticalShiftPt
        let isCompact = containerWidthPt < AppleDesignTokens.compactWidthThresholdPt
        self.layoutDensity = isCompact ? .compact320 : .standard
        self.keyGridHeightPt = (isLandscape || isCompact) ? 168.0 : 216.0
    }

    public var totalKeyboardHeightPt: Double {
        voiceBarHeightPt + keyGridHeightPt
    }
}

/// Active keyboard alpha/symbol plane and bilingual input mode.
public nonisolated enum KeyboardPlane: Sendable, Equatable {
    case englishQWERTY(shift: ShiftMode)
    case chinesePinyin
    case numbersAndPunctuation
    case codeAndSymbols

    public nonisolated enum ShiftMode: Sendable, Equatable {
        case lower
        case upperOnce
        case capsLocked
    }
}

/// Exhaustive Voice Bar interaction state machine (`principle-model-the-domain`, zero scattered booleans).
public nonisolated enum VoiceBarInteractionState: Sendable, Equatable {
    case idle
    case pressingHysteresis(
        startedAt: Millis,
        dragUpOffsetPt: Double,
        rubberBandedOffsetPt: Double
    )
    case pushToTalkCapturing(startedAt: Millis)
    case toggleToTalkCapturing(latchedAt: Millis)
    case handsFreeLocked(lockedAt: Millis)
    case polishing(sessionId: IpcSessionId)
    case undoWindow(
        stage: SharedUndoStage,
        polishedText: String,
        rawText: String,
        expiresAt: Millis
    )
    case coldSessionArming(requestedAt: Millis)
    case noticeBanner(kind: SharedNoticeKind, expiresAt: Millis)
}

/// Pure input events driving `VoiceBarReducer`.
public nonisolated enum VoiceBarEvent: Sendable, Equatable {
    case pillTouchDown(now: Millis, isAppWarm: Bool)
    case pillDragVertical(deltaUpPt: Double)
    case pillTouchUp(now: Millis)
    case cancelTapped(now: Millis)
    case returnKeyTapped(now: Millis)
    case undoChipTapped(now: Millis)
    case ipcTranscriptArrived(
        phase: SharedSessionPhase,
        sessionId: IpcSessionId,
        polishedCommit: String,
        rawTranscript: String,
        undoStage: SharedUndoStage,
        notice: SharedNoticeKind,
        isNewCommit: Bool,
        now: Millis
    )
    case timerTick(now: Millis)
}

/// Side effects emitted by `VoiceBarReducer` for the `UIInputViewController` shell to execute.
public nonisolated enum VoiceBarEffect: Sendable, Equatable {
    case fireTouchDownHaptic
    case fireSelectionSnapHaptic
    case armColdContainingApp
    case sendIpcCommand(SharedIpcCommand, now: Millis)
    case replaceDocumentText(oldText: String, newText: String)
    case clearInlinePreedit
}

/// Pure deterministic state reducer for the `44pt` Voice Bar (`220ms` hysteresis + `28pt` rubber-band swipe lock).
public nonisolated enum VoiceBarReducer {
    public static let pttHysteresisMs: UInt64 = 220
    public static let undoWindowDurationMs: UInt64 = 4_000
    public static let noticeDurationMs: UInt64 = 4_000

    public static func step(
        state: VoiceBarInteractionState,
        event: VoiceBarEvent
    ) -> (state: VoiceBarInteractionState, effects: [VoiceBarEffect]) {
        switch event {
        case let .pillTouchDown(now, isAppWarm):
            return handleTouchDown(state: state, now: now, isAppWarm: isAppWarm)

        case let .pillDragVertical(deltaUpPt):
            guard case let .pressingHysteresis(startedAt, _, _) = state else {
                return (state, [])
            }
            let clampedUp = max(0.0, deltaUpPt)
            let rubber = FluidPhysics.rubberband(
                delta: clampedUp,
                dimension: AppleDesignTokens.voiceBarHeightPt,
                constant: FluidPhysics.rubberBandConstant
            )
            if clampedUp >= AppleDesignTokens.swipeLockThresholdPt {
                return (
                    .handsFreeLocked(lockedAt: startedAt),
                    [
                        .fireSelectionSnapHaptic,
                        .sendIpcCommand(.swipeUpLock, now: startedAt)
                    ]
                )
            }
            return (
                .pressingHysteresis(
                    startedAt: startedAt,
                    dragUpOffsetPt: clampedUp,
                    rubberBandedOffsetPt: rubber
                ),
                []
            )

        case let .pillTouchUp(now):
            guard case let .pressingHysteresis(startedAt, _, _) = state else {
                if case .pushToTalkCapturing = state {
                    return (
                        .polishing(sessionId: .none),
                        [.sendIpcCommand(.triggerUp, now: now)]
                    )
                }
                return (state, [])
            }
            let heldMs = now.rawValue >= startedAt.rawValue ? (now.rawValue - startedAt.rawValue) : 0
            if heldMs < pttHysteresisMs {
                return (
                    .toggleToTalkCapturing(latchedAt: now),
                    [.sendIpcCommand(.triggerUp, now: now)]
                )
            }
            return (
                .polishing(sessionId: .none),
                [.sendIpcCommand(.triggerUp, now: now)]
            )

        case let .cancelTapped(now):
            switch state {
            case .idle:
                return (.idle, [])
            default:
                return (
                    .idle,
                    [
                        .clearInlinePreedit,
                        .sendIpcCommand(.cancel, now: now)
                    ]
                )
            }

        case let .returnKeyTapped(now):
            switch state {
            case .toggleToTalkCapturing, .handsFreeLocked:
                return (
                    .polishing(sessionId: .none),
                    [.sendIpcCommand(.enterCommit, now: now)]
                )
            default:
                return (state, [])
            }

        case let .undoChipTapped(now):
            guard case let .undoWindow(stage, polishedText, rawText, expiresAt) = state else {
                return (state, [])
            }
            switch stage {
            case .polishedActive:
                let fallbackRaw = rawText.isEmpty ? polishedText : rawText
                return (
                    .undoWindow(
                        stage: .revertedToRaw,
                        polishedText: polishedText,
                        rawText: fallbackRaw,
                        expiresAt: Millis(rawValue: max(expiresAt.rawValue, now.rawValue + 2_500))
                    ),
                    [
                        .fireSelectionSnapHaptic,
                        .replaceDocumentText(oldText: polishedText, newText: fallbackRaw),
                        .sendIpcCommand(.twoStageUndo, now: now)
                    ]
                )
            case .revertedToRaw:
                return (
                    .idle,
                    [
                        .fireSelectionSnapHaptic,
                        .replaceDocumentText(oldText: rawText, newText: ""),
                        .sendIpcCommand(.twoStageUndo, now: now)
                    ]
                )
            case .none:
                return (.idle, [])
            }

        case let .ipcTranscriptArrived(phase, sessionId, polishedCommit, rawTranscript, undoStage, notice, isNewCommit, now):
            if notice != .none {
                return (
                    .noticeBanner(
                        kind: notice,
                        expiresAt: Millis(rawValue: now.rawValue + noticeDurationMs)
                    ),
                    isNewCommit ? [.fireSelectionSnapHaptic] : []
                )
            }
            if isNewCommit && !polishedCommit.isEmpty {
                if case .handsFreeLocked = state {
                    return (state, [.fireSelectionSnapHaptic])
                }
                return (
                    .undoWindow(
                        stage: undoStage == .none ? .polishedActive : undoStage,
                        polishedText: polishedCommit,
                        rawText: rawTranscript,
                        expiresAt: Millis(rawValue: now.rawValue + undoWindowDurationMs)
                    ),
                    [.fireSelectionSnapHaptic]
                )
            }
            switch phase {
            case .polishing, .injecting:
                return (.polishing(sessionId: sessionId), [])
            case .idle:
                if case .undoWindow = state { return (state, []) }
                if case .noticeBanner = state { return (state, []) }
                return (.idle, [.clearInlinePreedit])
            case .capturing, .committedWatch, .notice:
                if case .coldSessionArming = state, phase == .capturing {
                    return (.toggleToTalkCapturing(latchedAt: now), [])
                }
                return (state, [])
            }

        case let .timerTick(now):
            switch state {
            case let .pressingHysteresis(startedAt, dragUp, _):
                if dragUp < 6.0 && now.rawValue >= startedAt.rawValue + pttHysteresisMs {
                    return (.pushToTalkCapturing(startedAt: startedAt), [])
                }
                return (state, [])
            case let .undoWindow(_, _, _, expiresAt):
                if now >= expiresAt {
                    return (.idle, [])
                }
                return (state, [])
            case let .noticeBanner(_, expiresAt):
                if now >= expiresAt {
                    return (.idle, [])
                }
                return (state, [])
            case let .coldSessionArming(requestedAt):
                if now.rawValue >= requestedAt.rawValue + 1_500 {
                    return (.idle, [])
                }
                return (state, [])
            default:
                return (state, [])
            }
        }
    }

    private static func handleTouchDown(
        state: VoiceBarInteractionState,
        now: Millis,
        isAppWarm: Bool
    ) -> (VoiceBarInteractionState, [VoiceBarEffect]) {
        switch state {
        case .toggleToTalkCapturing, .handsFreeLocked:
            return (
                .polishing(sessionId: .none),
                [
                    .fireTouchDownHaptic,
                    .sendIpcCommand(.enterCommit, now: now)
                ]
            )
        case .polishing:
            return (
                .pressingHysteresis(startedAt: now, dragUpOffsetPt: 0, rubberBandedOffsetPt: 0),
                [
                    .fireTouchDownHaptic,
                    .sendIpcCommand(.triggerDown, now: now)
                ]
            )
        default:
            if !isAppWarm {
                return (
                    .coldSessionArming(requestedAt: now),
                    [
                        .fireTouchDownHaptic,
                        .sendIpcCommand(.triggerDown, now: now),
                        .armColdContainingApp
                    ]
                )
            }
            return (
                .pressingHysteresis(startedAt: now, dragUpOffsetPt: 0, rubberBandedOffsetPt: 0),
                [
                    .fireTouchDownHaptic,
                    .sendIpcCommand(.triggerDown, now: now)
                ]
            )
        }
    }
}

/// Critically-damped / under-damped 120Hz 9-bar spring integrator (`stiffness: 380, damping: 28`).
public nonisolated struct WaveformSpringAnimator: Sendable {
    public private(set) var positions: NineBarVector = .idleFloor
    private var velocities: NineBarVector = .zero

    public init() {}

    public mutating func step(target: NineBarVector, dtSeconds: Double, reduceMotion: Bool) {
        if reduceMotion {
            positions = target
            velocities = .zero
            return
        }
        let clampedDt = min(max(dtSeconds, 1.0 / 240.0), 1.0 / 30.0)
        let k = Float(AppleDesignTokens.waveformBarStiffness)
        let c = Float(AppleDesignTokens.waveformBarDamping)
        let dt = Float(clampedDt)

        func advance(_ x: Float, _ v: inout Float, _ goal: Float) -> Float {
            let accel = -k * (x - goal) - c * v
            v += accel * dt
            return min(max(x + v * dt, 0.04), 1.0)
        }

        var v0 = velocities.b0, v1 = velocities.b1, v2 = velocities.b2
        var v3 = velocities.b3, v4 = velocities.b4, v5 = velocities.b5
        var v6 = velocities.b6, v7 = velocities.b7, v8 = velocities.b8

        let p0 = advance(positions.b0, &v0, max(target.b0, 0.06))
        let p1 = advance(positions.b1, &v1, max(target.b1, 0.06))
        let p2 = advance(positions.b2, &v2, max(target.b2, 0.06))
        let p3 = advance(positions.b3, &v3, max(target.b3, 0.06))
        let p4 = advance(positions.b4, &v4, max(target.b4, 0.06))
        let p5 = advance(positions.b5, &v5, max(target.b5, 0.06))
        let p6 = advance(positions.b6, &v6, max(target.b6, 0.06))
        let p7 = advance(positions.b7, &v7, max(target.b7, 0.06))
        let p8 = advance(positions.b8, &v8, max(target.b8, 0.06))

        positions = NineBarVector(b0: p0, b1: p1, b2: p2, b3: p3, b4: p4, b5: p5, b6: p6, b7: p7, b8: p8)
        velocities = NineBarVector(b0: v0, b1: v1, b2: v2, b3: v3, b4: v4, b5: v5, b6: v6, b7: v7, b8: v8)
    }
}

/// Zero-heap static bilingual QWERTY + Pinyin syllable composer (`< 12 KB` clean `__TEXT` pages).
public nonisolated struct BilingualInputComposer: Sendable, Equatable {
    public private(set) var plane: KeyboardPlane = .englishQWERTY(shift: .upperOnce)
    public private(set) var pinyinBuffer: String = ""

    private static let pinyinLexicon: [String: [String]] = [
        "a": ["啊", "阿"],
        "ai": ["爱", "AI"],
        "bu": ["不", "步", "部"],
        "ceshi": ["测试", "侧视图"],
        "chengxu": ["程序"],
        "daima": ["代码"],
        "de": ["的", "得", "地"],
        "diannao": ["电脑"],
        "fanyi": ["翻译"],
        "gongzuo": ["工作"],
        "hao": ["好", "号"],
        "he": ["和", "合"],
        "jintian": ["今天"],
        "jiushi": ["就是"],
        "keyi": ["可以"],
        "mingtian": ["明天"],
        "mo": ["默", "模"],
        "model": ["模型", "model"],
        "nage": ["那个"],
        "ni": ["你", "拟"],
        "nihao": ["你好", "您好"],
        "qing": ["请", "轻", "清"],
        "queren": ["确认"],
        "ranhou": ["然后"],
        "shi": ["是", "时", "事", "试"],
        "shijian": ["时间", "事件", "实践"],
        "shuru": ["输入", "输入法"],
        "shurufa": ["输入法"],
        "shuo": ["说"],
        "wenti": ["问题"],
        "wo": ["我", "握"],
        "women": ["我们"],
        "xianzai": ["现在"],
        "xiexie": ["谢谢"],
        "xitong": ["系统"],
        "xuyao": ["需要"],
        "yuyin": ["语音", "语义"],
        "zai": ["在", "再"],
        "zhege": ["这个"],
        "zhongwen": ["中文"]
    ]

    public static let qwertyRows: [[String]] = [
        ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
        ["a", "s", "d", "f", "g", "h", "j", "k", "l"],
        ["z", "x", "c", "v", "b", "n", "m"]
    ]

    public static let numberRows: [[String]] = [
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
        ["-", "/", ":", ";", "(", ")", "$", "&", "@", "\""],
        [".", ",", "?", "!", "'"]
    ]

    public static let symbolRows: [[String]] = [
        ["[", "]", "{", "}", "#", "%", "^", "*", "+", "="],
        ["_", "\\", "|", "~", "<", ">", "`", "=>", "::", "->"],
        [".", ",", "?", "!", "'"]
    ]

    public init() {}

    public var candidates: [String] {
        guard case .chinesePinyin = plane, !pinyinBuffer.isEmpty else {
            return []
        }
        if let exact = Self.pinyinLexicon[pinyinBuffer] {
            return exact + [pinyinBuffer]
        }
        var prefixMatches: [String] = []
        for (key, words) in Self.pinyinLexicon where key.hasPrefix(pinyinBuffer) {
            prefixMatches.append(contentsOf: words)
            if prefixMatches.count >= 5 { break }
        }
        prefixMatches.append(pinyinBuffer)
        return prefixMatches
    }

    public mutating func toggleLanguage() {
        pinyinBuffer = ""
        switch plane {
        case .englishQWERTY:
            plane = .chinesePinyin
        case .chinesePinyin:
            plane = .englishQWERTY(shift: .lower)
        case .numbersAndPunctuation, .codeAndSymbols:
            plane = .englishQWERTY(shift: .lower)
        }
    }

    public mutating func toggleShift() {
        guard case let .englishQWERTY(mode) = plane else { return }
        switch mode {
        case .lower: plane = .englishQWERTY(shift: .upperOnce)
        case .upperOnce: plane = .englishQWERTY(shift: .capsLocked)
        case .capsLocked: plane = .englishQWERTY(shift: .lower)
        }
    }

    public mutating func switchPlane(_ target: KeyboardPlane) {
        pinyinBuffer = ""
        plane = target
    }

    public mutating func handleCharacterKey(_ key: String, isSecureField: Bool) -> (insert: String?, marked: String?) {
        if case .chinesePinyin = plane, !isSecureField, key.count == 1, let scalar = key.unicodeScalars.first,
           CharacterSet.lowercaseLetters.contains(scalar) {
            pinyinBuffer.append(key.lowercased())
            return (insert: nil, marked: pinyinBuffer)
        }

        let output: String
        if case let .englishQWERTY(shift) = plane {
            switch shift {
            case .lower:
                output = key.lowercased()
            case .upperOnce:
                output = key.uppercased()
                plane = .englishQWERTY(shift: .lower)
            case .capsLocked:
                output = key.uppercased()
            }
        } else {
            output = key
        }
        return (insert: output, marked: nil)
    }

    public mutating func selectCandidate(at index: Int) -> String? {
        let list = candidates
        guard list.indices.contains(index) else { return nil }
        let chosen = list[index]
        pinyinBuffer = ""
        return chosen
    }

    public mutating func handleBackspace() -> (deleteBackwardInDocument: Bool, updatedMarked: String?) {
        if !pinyinBuffer.isEmpty {
            pinyinBuffer.removeLast()
            return (deleteBackwardInDocument: false, updatedMarked: pinyinBuffer)
        }
        return (deleteBackwardInDocument: true, updatedMarked: nil)
    }
}

/// 15-second post-commit `documentContextBeforeInput` diff watcher for implicit `UserLexicon` learning.
public nonisolated struct SurroundingEditWatcher: Sendable, Equatable {
    public static let watchDurationMs: UInt64 = 15_000

    private struct ArmedWatch: Sendable, Equatable {
        let baselinePrefix: String
        let committedText: String
        let armedAt: Millis
    }

    private var activeWatch: ArmedWatch?

    public init() {}

    public mutating func arm(
        beforeInputPriorToCommit: String,
        committedText: String,
        isSecureField: Bool,
        now: Millis
    ) {
        if isSecureField || committedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            activeWatch = nil
            return
        }
        activeWatch = ArmedWatch(
            baselinePrefix: beforeInputPriorToCommit,
            committedText: committedText,
            armedAt: now
        )
    }

    public mutating func clear() {
        activeWatch = nil
    }

    public mutating func observeContextChange(
        currentBeforeInput: String,
        isSecureField: Bool,
        now: Millis
    ) -> (original: String, corrected: String)? {
        if isSecureField {
            activeWatch = nil
            return nil
        }
        guard let watch = activeWatch else { return nil }
        if now.rawValue > watch.armedAt.rawValue + Self.watchDurationMs {
            activeWatch = nil
            return nil
        }
        guard currentBeforeInput.hasPrefix(watch.baselinePrefix) else {
            return nil
        }
        let editedSpan = String(currentBeforeInput.dropFirst(watch.baselinePrefix.count))
        guard !editedSpan.isEmpty, editedSpan != watch.committedText else {
            return nil
        }

        let origTokens = Self.tokenize(watch.committedText)
        let newTokens = Self.tokenize(editedSpan)
        guard !origTokens.isEmpty, !newTokens.isEmpty else { return nil }

        var prefixCount = 0
        while prefixCount < origTokens.count &&
              prefixCount < newTokens.count &&
              origTokens[prefixCount] == newTokens[prefixCount] {
            prefixCount += 1
        }

        var origEnd = origTokens.count
        var newEnd = newTokens.count
        while origEnd > prefixCount &&
              newEnd > prefixCount &&
              origTokens[origEnd - 1] == newTokens[newEnd - 1] {
            origEnd -= 1
            newEnd -= 1
        }

        let changedOrig = origTokens[prefixCount..<origEnd].joined(separator: " ")
            .trimmingCharacters(in: .punctuationCharacters.union(.whitespaces))
        let changedNew = newTokens[prefixCount..<newEnd].joined(separator: " ")
            .trimmingCharacters(in: .punctuationCharacters.union(.whitespaces))

        let anchorCount = prefixCount + (origTokens.count - origEnd)
        let hasSufficientAnchor = origTokens.count <= 2 || (anchorCount * 2 >= origTokens.count)

        guard hasSufficientAnchor,
              !changedOrig.isEmpty,
              !changedNew.isEmpty,
              changedOrig != changedNew,
              changedNew.utf8.count < 120 else {
            return nil
        }

        activeWatch = nil
        return (original: changedOrig, corrected: changedNew)
    }

    private static func tokenize(_ text: String) -> [String] {
        text.split(whereSeparator: \.isWhitespace).map(String.init)
    }
}
