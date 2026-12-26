import Foundation
import VoxFlowSharedIPC

#if canImport(SwiftUI)
import SwiftUI

/// Persistent `44pt` top Voice Bar + `0.0pt`-shift Bilingual QWERTY/Pinyin Keyboard root view.
public struct VoxFlowKeyboardRootView: View {
    public let model: KeyboardRenderSnapshot
    public let actions: KeyboardViewActions

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var colorContrast

    public init(model: KeyboardRenderSnapshot, actions: KeyboardViewActions) {
        self.model = model
        self.actions = actions
    }

    public var body: some View {
        VStack(spacing: 0) {
            VoiceBarView(
                model: model,
                actions: actions,
                isDark: colorScheme == .dark,
                reduceTransparency: reduceTransparency,
                reduceMotion: reduceMotion,
                highContrast: colorContrast == .increased
            )
            .frame(height: AppleDesignTokens.voiceBarHeightPt)

            BilingualKeyGridView(
                model: model,
                actions: actions,
                isDark: colorScheme == .dark,
                highContrast: colorContrast == .increased
            )
            .frame(height: model.geometry.keyGridHeightPt)
        }
        .frame(
            width: model.geometry.containerWidthPt,
            height: model.geometry.totalKeyboardHeightPt,
            alignment: .top
        )
    }
}

/// Immutable value-type render projection driving `VoxFlowKeyboardRootView` (`write-swift` §1).
public struct KeyboardRenderSnapshot: Sendable, Equatable {
    public let geometry: KeyboardGeometry
    public let interactionState: VoiceBarInteractionState
    public let contextProfile: SharedContextProfile
    public let plane: KeyboardPlane
    public let pinyinBuffer: String
    public let pinyinCandidates: [String]
    public let isSecureTextEntry: Bool
    public let needsInputModeSwitchKey: Bool
    public let usesTopBarGhostFallback: Bool
    public let ghostText: String
    public let elapsedLabel: String
    public let returnKeyTitle: String
    public let waveformBars: NineBarVector

    public init(
        geometry: KeyboardGeometry,
        interactionState: VoiceBarInteractionState,
        contextProfile: SharedContextProfile,
        plane: KeyboardPlane,
        pinyinBuffer: String,
        pinyinCandidates: [String],
        isSecureTextEntry: Bool,
        needsInputModeSwitchKey: Bool,
        usesTopBarGhostFallback: Bool,
        ghostText: String,
        elapsedLabel: String,
        returnKeyTitle: String,
        waveformBars: NineBarVector
    ) {
        self.geometry = geometry
        self.interactionState = interactionState
        self.contextProfile = contextProfile
        self.plane = plane
        self.pinyinBuffer = pinyinBuffer
        self.pinyinCandidates = pinyinCandidates
        self.isSecureTextEntry = isSecureTextEntry
        self.needsInputModeSwitchKey = needsInputModeSwitchKey
        self.usesTopBarGhostFallback = usesTopBarGhostFallback
        self.ghostText = ghostText
        self.elapsedLabel = elapsedLabel
        self.returnKeyTitle = returnKeyTitle
        self.waveformBars = waveformBars
    }
}

/// Synchronous `@MainActor` callbacks wired to `KeyboardViewController` (`write-swift` §6).
public struct KeyboardViewActions {
    public let onVoiceTouchDown: () -> Void
    public let onVoiceDragUp: (Double) -> Void
    public let onVoiceTouchUp: () -> Void
    public let onCancelVoice: () -> Void
    public let onUndoTapped: () -> Void
    public let onCharacterKey: (String) -> Void
    public let onCandidateSelected: (Int) -> Void
    public let onBackspace: () -> Void
    public let onSpace: () -> Void
    public let onReturn: () -> Void
    public let onShiftToggle: () -> Void
    public let onLanguageToggle: () -> Void
    public let onPlaneSwitch: (KeyboardPlane) -> Void
    public let onNextKeyboard: () -> Void

    public init(
        onVoiceTouchDown: @escaping () -> Void,
        onVoiceDragUp: @escaping (Double) -> Void,
        onVoiceTouchUp: @escaping () -> Void,
        onCancelVoice: @escaping () -> Void,
        onUndoTapped: @escaping () -> Void,
        onCharacterKey: @escaping (String) -> Void,
        onCandidateSelected: @escaping (Int) -> Void,
        onBackspace: @escaping () -> Void,
        onSpace: @escaping () -> Void,
        onReturn: @escaping () -> Void,
        onShiftToggle: @escaping () -> Void,
        onLanguageToggle: @escaping () -> Void,
        onPlaneSwitch: @escaping (KeyboardPlane) -> Void,
        onNextKeyboard: @escaping () -> Void
    ) {
        self.onVoiceTouchDown = onVoiceTouchDown
        self.onVoiceDragUp = onVoiceDragUp
        self.onVoiceTouchUp = onVoiceTouchUp
        self.onCancelVoice = onCancelVoice
        self.onUndoTapped = onUndoTapped
        self.onCharacterKey = onCharacterKey
        self.onCandidateSelected = onCandidateSelected
        self.onBackspace = onBackspace
        self.onSpace = onSpace
        self.onReturn = onReturn
        self.onShiftToggle = onShiftToggle
        self.onLanguageToggle = onLanguageToggle
        self.onPlaneSwitch = onPlaneSwitch
        self.onNextKeyboard = onNextKeyboard
    }
}

struct VoiceBarView: View {
    let model: KeyboardRenderSnapshot
    let actions: KeyboardViewActions
    let isDark: Bool
    let reduceTransparency: Bool
    let reduceMotion: Bool
    let highContrast: Bool

    @State private var isPressingVoicePill = false

    private var isCompact: Bool {
        model.geometry.layoutDensity == .compact320
    }

    private var isPolishing: Bool {
        if case .polishing = model.interactionState { return true }
        return false
    }

    var body: some View {
        HStack(spacing: isCompact ? 6 : 8) {
            leadingStatusOrCandidates
            Spacer(minLength: 4)
            trailingControls
        }
        .padding(.horizontal, isCompact ? 8 : 12)
        .frame(height: AppleDesignTokens.voiceBarHeightPt)
        .background(barSurfaceColor)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(hairlineColor)
                .frame(height: highContrast ? 1.5 : 0.5)
        }
    }

    @ViewBuilder
    private var leadingStatusOrCandidates: some View {
        switch model.interactionState {
        case .idle:
            if !model.pinyinCandidates.isEmpty {
                pinyinCandidateStrip
            } else {
                contextAndSecureBadges
            }

        case let .pressingHysteresis(_, dragUp, rubberOffset):
            HStack(spacing: 6) {
                waveformCanvas(tint: signalRecColor)
                if !isCompact {
                    Text(dragUp >= 8 ? "Slide up to lock" : "Listening")
                        .font(.system(size: AppleDesignTokens.microFontPt, weight: .medium))
                        .foregroundStyle(primaryInkColor)
                        .offset(y: -min(rubberOffset * 0.25, 4.0))
                }
            }

        case .pushToTalkCapturing, .toggleToTalkCapturing, .handsFreeLocked, .polishing:
            HStack(spacing: 8) {
                waveformCanvas(tint: activeWaveformTint)
                if model.usesTopBarGhostFallback && !model.ghostText.isEmpty {
                    fallbackGhostPreview
                } else {
                    Text(model.elapsedLabel.isEmpty ? "0:00" : model.elapsedLabel)
                        .font(.system(size: AppleDesignTokens.microFontPt, weight: .semibold))
                        .monospacedDigit()
                        .foregroundStyle(secondaryInkColor)
                        .fixedSize()
                }
            }

        case let .undoWindow(stage, _, _, _):
            Button(action: actions.onUndoTapped) {
                HStack(spacing: 5) {
                    Image(systemName: "arrow.uturn.backward")
                        .font(.system(size: 11, weight: .semibold))
                    Text(stage == .polishedActive ? (isCompact ? "Raw" : "Undo Polish") : "Clear")
                        .font(.system(size: 12, weight: .semibold))
                        .fixedSize()
                }
                .padding(.horizontal, 10)
                .frame(height: 30)
                .background(
                    Capsule(style: .continuous)
                        .fill(signalPolishColor.opacity(0.16))
                )
                .foregroundStyle(primaryInkColor)
            }
            .buttonStyle(.plain)

        case .coldSessionArming:
            HStack(spacing: 6) {
                Circle()
                    .fill(signalRecColor)
                    .frame(width: 7, height: 7)
                Text(isCompact ? "Arming" : "Arming audio engine")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(primaryInkColor)
                    .lineLimit(1)
            }

        case let .noticeBanner(kind, _):
            Text(kind.voiceBarCopy)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(primaryInkColor)
                .lineLimit(1)
        }
    }

    private var contextAndSecureBadges: some View {
        HStack(spacing: 6) {
            Text(model.contextProfile.badgeTitle)
                .font(.system(size: AppleDesignTokens.microFontPt, weight: .semibold))
                .tracking(0.16)
                .padding(.horizontal, 8)
                .frame(height: 24)
                .background(
                    Capsule(style: .continuous)
                        .strokeBorder(hairlineColor, lineWidth: 1)
                )
                .foregroundStyle(secondaryInkColor)
                .fixedSize()

            if model.isSecureTextEntry {
                HStack(spacing: 3) {
                    Image(systemName: "lock.shield.fill")
                        .font(.system(size: 10, weight: .semibold))
                    if !isCompact {
                        Text("Private")
                            .font(.system(size: AppleDesignTokens.microFontPt, weight: .semibold))
                    }
                }
                .foregroundStyle(signalOkColor)
                .fixedSize()
            }
        }
    }

    private var pinyinCandidateStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(Array(model.pinyinCandidates.enumerated()), id: \.offset) { idx, candidate in
                    Button {
                        actions.onCandidateSelected(idx)
                    } label: {
                        Text(candidate)
                            .font(.system(size: 15, weight: idx == 0 ? .semibold : .regular))
                            .foregroundStyle(primaryInkColor)
                            .padding(.horizontal, 8)
                            .frame(height: 30)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private var fallbackGhostPreview: some View {
        let pol = isPolishing
        let rm = reduceMotion
        return Text(String(model.ghostText.suffix(120)))
            .font(.system(size: 13, weight: .regular))
            .lineLimit(2)
            .multilineTextAlignment(.leading)
            .foregroundStyle(primaryInkColor)
            .frame(maxWidth: .infinity, alignment: .leading)
            .visualEffect { [pol, rm] content, _ in
                content.blur(radius: (pol && !rm) ? AppleDesignTokens.polishBlurRadiusPt : 0)
            }
    }

    @ViewBuilder
    private var trailingControls: some View {
        HStack(spacing: 6) {
            if isActiveVoiceSession {
                Button(action: actions.onCancelVoice) {
                    Image(systemName: "xmark")
                        .font(.system(size: 12, weight: .bold))
                        .foregroundStyle(secondaryInkColor)
                        .frame(width: 30, height: 30)
                        .background(Circle().fill(hairlineColor))
                }
                .buttonStyle(.plain)
            }

            voiceTriggerPill
        }
        .fixedSize()
    }

    private var voiceTriggerPill: some View {
        let scale = isPressingVoicePill && !reduceMotion ? AppleDesignTokens.scalePressActive : 1.0
        return HStack(spacing: 6) {
            Image(systemName: pillIconName)
                .font(.system(size: 13, weight: .semibold))
            Text(pillLabelCopy)
                .font(.system(size: 13, weight: .semibold))
                .lineLimit(1)
        }
        .padding(.horizontal, isCompact ? 10 : 14)
        .frame(height: 32)
        .background(
            Capsule(style: .continuous)
                .fill(pillFillColor)
        )
        .overlay {
            Capsule(style: .continuous)
                .strokeBorder(hairlineColor, lineWidth: 1)
        }
        .foregroundStyle(pillForegroundColor)
        .scaleEffect(scale)
        .animation(
            reduceMotion
                ? .linear(duration: 0.01)
                : .spring(
                    response: AppleDesignTokens.defaultSpringResponse,
                    dampingFraction: AppleDesignTokens.defaultSpringDamping
                ),
            value: isPressingVoicePill
        )
        .contentShape(Capsule(style: .continuous))
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { value in
                    if !isPressingVoicePill {
                        isPressingVoicePill = true
                        actions.onVoiceTouchDown()
                    }
                    let upwardDelta = max(0.0, Double(-value.translation.height))
                    actions.onVoiceDragUp(upwardDelta)
                }
                .onEnded { _ in
                    if isPressingVoicePill {
                        isPressingVoicePill = false
                        actions.onVoiceTouchUp()
                    }
                }
        )
    }

    private func waveformCanvas(tint: Color) -> some View {
        Canvas { context, size in
            let barCount = 9
            let barWidth: CGFloat = 2.5
            let spacing: CGFloat = 2.5
            let totalW = CGFloat(barCount) * barWidth + CGFloat(barCount - 1) * spacing
            let originX = max((size.width - totalW) * 0.5, 0)

            for i in 0..<barCount {
                let amp = CGFloat(min(max(model.waveformBars[i], 0.08), 1.0))
                let h = max(4.0, amp * (size.height - 6.0))
                let rect = CGRect(
                    x: originX + CGFloat(i) * (barWidth + spacing),
                    y: (size.height - h) * 0.5,
                    width: barWidth,
                    height: h
                )
                context.fill(Path(roundedRect: rect, cornerRadius: 1.25), with: .color(tint))
            }
        }
        .frame(width: 44, height: 26)
    }

    private var isActiveVoiceSession: Bool {
        switch model.interactionState {
        case .pressingHysteresis, .pushToTalkCapturing, .toggleToTalkCapturing, .handsFreeLocked, .polishing:
            true
        default:
            false
        }
    }

    private var pillIconName: String {
        switch model.interactionState {
        case .handsFreeLocked: "lock.fill"
        case .toggleToTalkCapturing, .pushToTalkCapturing, .pressingHysteresis: "waveform"
        case .polishing: "checkmark.circle"
        default: "mic.fill"
        }
    }

    private var pillLabelCopy: String {
        switch model.interactionState {
        case .handsFreeLocked:
            isCompact ? "Done" : "Locked"
        case .toggleToTalkCapturing:
            "Done"
        case .pushToTalkCapturing, .pressingHysteresis:
            isCompact ? "Speak" : "Release"
        case .polishing:
            "Refining"
        default:
            isCompact ? "Speak" : "Hold or tap"
        }
    }

    private var activeWaveformTint: Color {
        switch model.interactionState {
        case .handsFreeLocked: signalLockedColor
        case .polishing: signalPolishColor
        default: signalRecColor
        }
    }

    private var pillFillColor: Color {
        switch model.interactionState {
        case .handsFreeLocked: signalLockedColor
        case .toggleToTalkCapturing, .pushToTalkCapturing, .pressingHysteresis: signalRecColor
        case .polishing: signalPolishColor
        default: cardSurfaceColor
        }
    }

    private var pillForegroundColor: Color {
        if isActiveVoiceSession {
            return .white
        }
        return primaryInkColor
    }

    private var barSurfaceColor: Color {
        let tok: AppleDesignTokens.RGBA = if reduceTransparency {
            isDark ? AppleDesignTokens.darkSurfaceHudReducedTransparency : AppleDesignTokens.lightSurfaceHudReducedTransparency
        } else {
            isDark ? AppleDesignTokens.darkSurfaceHud : AppleDesignTokens.lightSurfaceHud
        }
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var cardSurfaceColor: Color {
        let tok = isDark ? AppleDesignTokens.darkSurfaceCard : AppleDesignTokens.lightSurfaceCard
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var hairlineColor: Color {
        if highContrast {
            return primaryInkColor.opacity(0.45)
        }
        let tok = isDark ? AppleDesignTokens.darkBorderHairline : AppleDesignTokens.lightBorderHairline
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var primaryInkColor: Color {
        let tok = isDark ? AppleDesignTokens.darkInkPrimary : AppleDesignTokens.lightInkPrimary
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var secondaryInkColor: Color {
        if highContrast { return primaryInkColor }
        let tok = isDark ? AppleDesignTokens.darkInkSecondary : AppleDesignTokens.lightInkSecondary
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var signalRecColor: Color {
        let tok = isDark ? AppleDesignTokens.darkSignalRec : AppleDesignTokens.lightSignalRec
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var signalLockedColor: Color {
        let tok = isDark ? AppleDesignTokens.darkSignalLocked : AppleDesignTokens.lightSignalLocked
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var signalPolishColor: Color {
        let tok = isDark ? AppleDesignTokens.darkSignalPolish : AppleDesignTokens.lightSignalPolish
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }

    private var signalOkColor: Color {
        let tok = isDark ? AppleDesignTokens.darkSignalOk : AppleDesignTokens.lightSignalOk
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }
}

struct BilingualKeyGridView: View {
    let model: KeyboardRenderSnapshot
    let actions: KeyboardViewActions
    let isDark: Bool
    let highContrast: Bool

    private var activeRows: [[String]] {
        switch model.plane {
        case .englishQWERTY, .chinesePinyin:
            BilingualInputComposer.qwertyRows
        case .numbersAndPunctuation:
            BilingualInputComposer.numberRows
        case .codeAndSymbols:
            BilingualInputComposer.symbolRows
        }
    }

    private var isCompact: Bool {
        model.geometry.layoutDensity == .compact320
    }

    var body: some View {
        let rowSpacing: CGFloat = isCompact ? 5 : 7
        let keyHeight: CGFloat = max(32, (CGFloat(model.geometry.keyGridHeightPt) - rowSpacing * 5) / 4.0)

        VStack(spacing: rowSpacing) {
            keyRow(activeRows[0], keyHeight: keyHeight)
            keyRow(activeRows[1], keyHeight: keyHeight)
                .padding(.horizontal, isAlphaPlane ? (isCompact ? 8 : 14) : 0)
            thirdRow(keyHeight: keyHeight)
            bottomModifierRow(keyHeight: keyHeight)
        }
        .padding(.horizontal, isCompact ? 3 : 5)
        .padding(.vertical, rowSpacing * 0.5)
        .frame(height: model.geometry.keyGridHeightPt)
    }

    private var isAlphaPlane: Bool {
        switch model.plane {
        case .englishQWERTY, .chinesePinyin: true
        case .numbersAndPunctuation, .codeAndSymbols: false
        }
    }

    private func keyRow(_ keys: [String], keyHeight: CGFloat) -> some View {
        HStack(spacing: isCompact ? 4 : 6) {
            ForEach(keys, id: \.self) { rawKey in
                let label = displayKeyLabel(rawKey)
                KeyCapButton(
                    title: label,
                    height: keyHeight,
                    isDark: isDark,
                    highContrast: highContrast,
                    isProminent: true
                ) {
                    actions.onCharacterKey(rawKey)
                }
            }
        }
    }

    private func thirdRow(keyHeight: CGFloat) -> some View {
        HStack(spacing: isCompact ? 4 : 6) {
            switch model.plane {
            case let .englishQWERTY(shift):
                KeyCapButton(
                    systemImage: shift == .capsLocked ? "capslock.fill" : (shift == .upperOnce ? "shift.fill" : "shift"),
                    width: isCompact ? 34 : 42,
                    height: keyHeight,
                    isDark: isDark,
                    highContrast: highContrast,
                    isProminent: false,
                    action: actions.onShiftToggle
                )
            case .chinesePinyin:
                KeyCapButton(
                    title: "，",
                    width: isCompact ? 34 : 42,
                    height: keyHeight,
                    isDark: isDark,
                    highContrast: highContrast,
                    isProminent: false
                ) {
                    actions.onCharacterKey("，")
                }
            case .numbersAndPunctuation:
                KeyCapButton(
                    title: "#+=",
                    width: isCompact ? 38 : 44,
                    height: keyHeight,
                    isDark: isDark,
                    highContrast: highContrast,
                    isProminent: false
                ) {
                    actions.onPlaneSwitch(.codeAndSymbols)
                }
            case .codeAndSymbols:
                KeyCapButton(
                    title: "123",
                    width: isCompact ? 38 : 44,
                    height: keyHeight,
                    isDark: isDark,
                    highContrast: highContrast,
                    isProminent: false
                ) {
                    actions.onPlaneSwitch(.numbersAndPunctuation)
                }
            }

            keyRow(activeRows[2], keyHeight: keyHeight)

            KeyCapButton(
                systemImage: "delete.left",
                width: isCompact ? 34 : 42,
                height: keyHeight,
                isDark: isDark,
                highContrast: highContrast,
                isProminent: false,
                action: actions.onBackspace
            )
        }
    }

    private func bottomModifierRow(keyHeight: CGFloat) -> some View {
        HStack(spacing: isCompact ? 4 : 6) {
            KeyCapButton(
                title: isAlphaPlane ? "123" : "ABC",
                width: isCompact ? 36 : 44,
                height: keyHeight,
                isDark: isDark,
                highContrast: highContrast,
                isProminent: false
            ) {
                if isAlphaPlane {
                    actions.onPlaneSwitch(.numbersAndPunctuation)
                } else {
                    actions.onPlaneSwitch(.englishQWERTY(shift: .lower))
                }
            }

            if model.needsInputModeSwitchKey {
                KeyCapButton(
                    systemImage: "globe",
                    width: isCompact ? 32 : 38,
                    height: keyHeight,
                    isDark: isDark,
                    highContrast: highContrast,
                    isProminent: false,
                    action: actions.onNextKeyboard
                )
            }

            KeyCapButton(
                title: languageToggleTitle,
                width: isCompact ? 36 : 44,
                height: keyHeight,
                isDark: isDark,
                highContrast: highContrast,
                isProminent: false,
                action: actions.onLanguageToggle
            )

            KeyCapButton(
                title: spacebarTitle,
                height: keyHeight,
                isDark: isDark,
                highContrast: highContrast,
                isProminent: true,
                action: actions.onSpace
            )

            KeyCapButton(
                title: model.returnKeyTitle,
                width: isCompact ? 56 : 74,
                height: keyHeight,
                isDark: isDark,
                highContrast: highContrast,
                isProminent: false,
                action: actions.onReturn
            )
        }
    }

    private var languageToggleTitle: String {
        if case .chinesePinyin = model.plane {
            return "中/EN"
        }
        return "EN/中"
    }

    private var spacebarTitle: String {
        if case .chinesePinyin = model.plane {
            return model.pinyinBuffer.isEmpty ? "空格" : model.pinyinBuffer
        }
        return isCompact ? "space" : "VoxFlow"
    }

    private func displayKeyLabel(_ raw: String) -> String {
        if case let .englishQWERTY(shift) = model.plane, shift != .lower {
            return raw.uppercased()
        }
        return raw
    }
}

private struct KeyCapButton: View {
    var title: String?
    var systemImage: String?
    var width: CGFloat?
    let height: CGFloat
    let isDark: Bool
    let highContrast: Bool
    let isProminent: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Group {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 15, weight: .medium))
                } else if let title {
                    Text(title)
                        .font(.system(size: title.count > 2 ? 13 : 17, weight: title.count > 2 ? .medium : .regular))
                        .lineLimit(1)
                }
            }
            .foregroundStyle(inkColor)
            .frame(maxWidth: width == nil ? .infinity : width)
            .frame(width: width, height: height)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(fillColor)
            )
            .overlay {
                if highContrast {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .strokeBorder(inkColor.opacity(0.4), lineWidth: 1)
                }
            }
        }
        .buttonStyle(InstantPressKeyStyle())
    }

    private var fillColor: Color {
        if isProminent {
            let tok = isDark ? AppleDesignTokens.darkSurfaceHudElevated : AppleDesignTokens.lightSurfaceCard
            return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: 1.0)
        }
        let tok = isDark ? AppleDesignTokens.darkSurfaceCard : AppleDesignTokens.lightSurfaceHudElevated
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: 0.92)
    }

    private var inkColor: Color {
        let tok = isDark ? AppleDesignTokens.darkInkPrimary : AppleDesignTokens.lightInkPrimary
        return Color(.sRGB, red: tok.r, green: tok.g, blue: tok.b, opacity: tok.a)
    }
}

private extension AppleDesignTokens {
    static let darkSurfaceHudElevated = RGBA(r: 0.19, g: 0.21, b: 0.24, a: 1.0)
    static let lightSurfaceHudElevated = RGBA(r: 0.84, g: 0.85, b: 0.88, a: 1.0)
}

private struct InstantPressKeyStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? AppleDesignTokens.scalePressActive : 1.0)
            .animation(.easeOut(duration: 0.08), value: configuration.isPressed)
    }
}
#endif
