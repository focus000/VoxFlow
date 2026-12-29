import Foundation
import VoxFlowSharedIPC

#if canImport(SwiftUI)
import SwiftUI

#if canImport(UIKit)
import UIKit
#endif

/// Zero-config iOS Companion App root screen (2-step Keyboard Setup + Sandbox, Quick Scratchpad, and Momentum `UserLexicon`).
public struct VoxFlowCompanionView: View {
    @Bindable var store: VoxFlowAppStore

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var colorContrast

    public init(store: VoxFlowAppStore) {
        self.store = store
    }

    private var isDark: Bool { colorScheme == .dark }
    private var highContrast: Bool { colorContrast == .increased }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    headerStatusBanner
                    onboardingAndSandboxCard
                    ankerRecordingBeanCard
                    quickScratchpadCard
                    personalLexiconCard
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 14)
            }
            .background(companionSurfaceColor.ignoresSafeArea())
            .navigationTitle("VoxFlow")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
        }
        .task {
            await store.armEngineIfNeeded()
        }
        .onOpenURL { url in
            Task {
                await store.handleIncomingURL(url)
            }
        }
    }

    private var headerStatusBanner: some View {
        HStack(spacing: 10) {
            Circle()
                .fill(statusDotColor)
                .frame(width: 8, height: 8)

            Text(statusHeadlineCopy)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(primaryInkColor)

            Spacer(minLength: 8)

            if store.engineState != .cold {
                Button {
                    store.toggleMicrophoneMute()
                } label: {
                    Text(store.engineState == .pausedMuted ? "Resume" : "Pause Mic")
                        .font(.system(size: 12, weight: .semibold))
                        .padding(.horizontal, 10)
                        .frame(height: 28)
                        .background(Capsule(style: .continuous).strokeBorder(hairlineColor, lineWidth: 1))
                        .foregroundStyle(primaryInkColor)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 44)
        .background(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(cardSurfaceColor)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(hairlineColor, lineWidth: 1)
        }
    }

    private var onboardingAndSandboxCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Enable Keyboard in Two Steps")
                .font(.system(size: AppleDesignTokens.titleFontPt, weight: .semibold))
                .tracking(-0.44)
                .foregroundStyle(primaryInkColor)

            HStack(alignment: .center, spacing: 12) {
                stepNumberBadge(1)
                Text("Open Settings, tap Keyboards, enable VoxFlow and Full Access.")
                    .font(.system(size: 15))
                    .foregroundStyle(secondaryInkColor)
                Spacer(minLength: 4)
                Button("Settings") {
                    store.openSystemKeyboardSettings()
                }
                .font(.system(size: 13, weight: .semibold))
                .padding(.horizontal, 12)
                .frame(height: 32)
                .background(Capsule(style: .continuous).fill(primaryInkColor))
                .foregroundStyle(cardSurfaceColor)
                .buttonStyle(.plain)
            }

            HStack(alignment: .center, spacing: 12) {
                stepNumberBadge(2)
                Text("Hold Globe on the keyboard below, pick VoxFlow, and speak.")
                    .font(.system(size: 15))
                    .foregroundStyle(secondaryInkColor)
            }

            TextField(
                "Try saying: Send it tomorrow at 3, wait no, 4pm",
                text: Binding(
                    get: { store.sandboxText },
                    set: { store.updateSandboxText($0) }
                ),
                axis: .vertical
            )
            .font(.system(size: AppleDesignTokens.mobileInputMinFontPt))
            .lineLimit(2...4)
            .padding(12)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(companionSurfaceColor)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(hairlineColor, lineWidth: 1)
            }
        }
        .padding(16)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(cardSurfaceColor)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(hairlineColor, lineWidth: 1)
        }
    }

    private var ankerRecordingBeanCard: some View {
        let bean = store.beanStatus
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Circle()
                    .fill(beanIndicatorColor(bean))
                    .frame(width: 8, height: 8)

                Text(beanCardTitle(bean))
                    .font(.system(size: 16, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(primaryInkColor)

                Spacer(minLength: 8)

                beanPrimaryActionButton(bean)
            }

            Text(beanSubtitleCopy(bean))
                .font(.system(size: 13))
                .monospacedDigit()
                .foregroundStyle(secondaryInkColor)

            if bean.phase.isConnectedAndReady {
                HStack(spacing: 10) {
                    Button {
                        store.toggleAnkerBeanHotMic()
                    } label: {
                        Text(bean.hotMicStandby ? "Hot-Mic Standby On" : "Enable Hot-Mic Standby")
                            .font(.system(size: 13, weight: .semibold))
                            .padding(.horizontal, 12)
                            .frame(height: 32)
                            .background(
                                Capsule(style: .continuous)
                                    .fill(bean.hotMicStandby ? jadeColor.opacity(0.18) : companionSurfaceColor)
                            )
                            .overlay {
                                Capsule(style: .continuous)
                                    .strokeBorder(bean.hotMicStandby ? jadeColor : hairlineColor, lineWidth: 1)
                            }
                            .foregroundStyle(primaryInkColor)
                    }
                    .buttonStyle(.plain)

                    Spacer()
                }
            } else if bean.phase == .authLocked {
                Button {
                    store.pasteAnkerBeanBindingKeyFromClipboard()
                } label: {
                    Text("Paste Key JSON")
                        .font(.system(size: 13, weight: .semibold))
                        .padding(.horizontal, 12)
                        .frame(height: 32)
                        .background(Capsule(style: .continuous).fill(primaryInkColor))
                        .foregroundStyle(cardSurfaceColor)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(16)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(cardSurfaceColor)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(hairlineColor, lineWidth: 1)
        }
    }

    @ViewBuilder
    private func beanPrimaryActionButton(_ bean: IOSBeanStatusSnapshot) -> some View {
        switch bean.phase {
        case .unpaired:
            Button {
                store.pairAnkerBean()
            } label: {
                Text("Pair")
                    .font(.system(size: 13, weight: .semibold))
                    .padding(.horizontal, 14)
                    .frame(height: 32)
                    .background(Capsule(style: .continuous).fill(primaryInkColor))
                    .foregroundStyle(cardSurfaceColor)
            }
            .buttonStyle(.plain)

        case .scanning, .connecting, .handshaking, .awaitingCaseButton:
            Button {
                store.unpairAnkerBean()
            } label: {
                Text(bean.hasPairedDevice && bean.phase != .awaitingCaseButton ? "Unpair" : "Cancel")
                    .font(.system(size: 13, weight: .semibold))
                    .padding(.horizontal, 12)
                    .frame(height: 32)
                    .background(Capsule(style: .continuous).strokeBorder(hairlineColor, lineWidth: 1))
                    .foregroundStyle(primaryInkColor)
            }
            .buttonStyle(.plain)

        case .authLocked, .readyIdle, .startingStream, .streamingLive, .drainingTail:
            Button {
                store.unpairAnkerBean()
            } label: {
                Text("Unpair")
                    .font(.system(size: 13, weight: .semibold))
                    .padding(.horizontal, 12)
                    .frame(height: 32)
                    .background(Capsule(style: .continuous).strokeBorder(hairlineColor, lineWidth: 1))
                    .foregroundStyle(primaryInkColor)
            }
            .buttonStyle(.plain)
        }
    }

    private func beanCardTitle(_ bean: IOSBeanStatusSnapshot) -> String {
        if bean.phase.isConnectedAndReady, let pct = bean.beanBatteryPct {
            return "Anker Recording Bean · \(pct)%"
        }
        return "Anker Recording Bean"
    }

    private func beanSubtitleCopy(_ bean: IOSBeanStatusSnapshot) -> String {
        switch bean.phase {
        case .unpaired:
            return "Press the physical button on your Soundcore Work to dictate into any iOS app in the background."
        case .awaitingCaseButton:
            return "Press the charging case button within 60 seconds to confirm pairing."
        case .authLocked:
            return "This Recording Bean is bound to another app. Unbind it or paste your key JSON."
        case .scanning, .connecting, .handshaking:
            return bean.statusText.isEmpty ? "Connecting over Bluetooth Low Energy." : bean.statusText
        case .readyIdle, .startingStream, .streamingLive, .drainingTail:
            var parts: [String] = []
            if !bean.statusText.isEmpty {
                parts.append(bean.statusText)
            }
            if !bean.firmware.isEmpty {
                parts.append("FW \(bean.firmware)")
            }
            if let casePct = bean.caseBatteryPct {
                parts.append("Case \(casePct)%")
            }
            return parts.isEmpty ? "Connected over Bluetooth Low Energy." : parts.joined(separator: " · ")
        }
    }

    private func beanIndicatorColor(_ bean: IOSBeanStatusSnapshot) -> Color {
        switch bean.phase {
        case .streamingLive, .drainingTail:
            return vermilionColor
        case .readyIdle, .startingStream:
            return jadeColor
        case .scanning, .connecting, .handshaking, .awaitingCaseButton, .authLocked:
            return amberColor
        case .unpaired:
            return secondaryInkColor
        }
    }

    private var quickScratchpadCard: some View {
        let isPolishing: Bool = if case .polishing = store.engineState { true } else { false }
        let isCapturing: Bool = if case .capturing = store.engineState { true } else { false }
        let rm = reduceMotion

        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Quick Voice Scratchpad")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(primaryInkColor)

                Spacer()

                if isCapturing {
                    Text(String(format: "%d:%02d", store.elapsedSeconds / 60, store.elapsedSeconds % 60))
                        .font(.system(size: 12, weight: .semibold))
                        .monospacedDigit()
                        .foregroundStyle(vermilionColor)
                }
            }

            TextEditor(
                text: Binding(
                    get: { store.scratchpadText },
                    set: { store.updateScratchpadText($0) }
                )
            )
            .font(.system(size: AppleDesignTokens.mobileInputMinFontPt))
            .scrollContentBackground(.hidden)
            .frame(minHeight: 96)
            .padding(8)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(companionSurfaceColor)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(hairlineColor, lineWidth: 1)
            }
            .visualEffect { [isPolishing, rm] content, _ in
                content.blur(radius: (isPolishing && !rm) ? AppleDesignTokens.polishBlurRadiusPt : 0)
            }

            HStack(spacing: 10) {
                Button {
                    store.toggleScratchpadCapture()
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: isCapturing ? "stop.fill" : "mic.fill")
                            .font(.system(size: 13, weight: .semibold))
                        Text(isCapturing ? "Commit Note" : "Speak Note")
                            .font(.system(size: 14, weight: .semibold))
                    }
                    .padding(.horizontal, 14)
                    .frame(height: 36)
                    .background(
                        Capsule(style: .continuous)
                            .fill(isCapturing ? vermilionColor : primaryInkColor)
                    )
                    .foregroundStyle(isCapturing ? Color.white : cardSurfaceColor)
                }
                .buttonStyle(.plain)

                Spacer()

                if !store.scratchpadText.isEmpty {
                    Button("Copy") {
                        #if canImport(UIKit) && os(iOS)
                        UIPasteboard.general.string = store.scratchpadText
                        #endif
                    }
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(primaryInkColor)
                    .buttonStyle(.plain)

                    Button("Clear") {
                        store.clearScratchpad()
                    }
                    .font(.system(size: 13, weight: .regular))
                    .foregroundStyle(secondaryInkColor)
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(16)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(cardSurfaceColor)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(hairlineColor, lineWidth: 1)
        }
    }

    private var personalLexiconCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Learned Vocabulary")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(primaryInkColor)

                Spacer()

                Text("\(store.lexiconItems.count)")
                    .font(.system(size: 12, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(secondaryInkColor)
            }

            Text("VoxFlow learns corrections when you edit committed text. Flick left to remove an entry.")
                .font(.system(size: 13))
                .foregroundStyle(secondaryInkColor)

            if store.lexiconItems.isEmpty {
                Text("No custom terms recorded yet.")
                    .font(.system(size: 14))
                    .foregroundStyle(secondaryInkColor)
                    .padding(.vertical, 10)
            } else {
                VStack(spacing: 8) {
                    ForEach(store.lexiconItems) { item in
                        MomentumSwipeLexiconRow(
                            item: item,
                            isDark: isDark,
                            reduceMotion: reduceMotion,
                            primaryInk: primaryInkColor,
                            secondaryInk: secondaryInkColor,
                            surface: companionSurfaceColor,
                            hairline: hairlineColor,
                            deleteTint: vermilionColor
                        ) {
                            store.deleteLexiconItem(id: item.id)
                        }
                    }
                }
            }
        }
        .padding(16)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(cardSurfaceColor)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(hairlineColor, lineWidth: 1)
        }
    }

    private func stepNumberBadge(_ number: Int) -> some View {
        Text("\(number)")
            .font(.system(size: 12, weight: .bold))
            .monospacedDigit()
            .frame(width: 24, height: 24)
            .background(Circle().fill(hairlineColor))
            .foregroundStyle(primaryInkColor)
    }

    private var statusHeadlineCopy: String {
        switch store.engineState {
        case .cold:
            "Local Neural Engine Standby"
        case .prewarmingANE:
            "Warming Local Neural Engine"
        case .armedStandby:
            "Voice Keyboard Ready Across Apps"
        case let .capturing(_, profile):
            "Listening (\(profile.badgeTitle))"
        case .polishing:
            "Refining Transcript"
        case .pausedMuted:
            "Microphone Paused"
        case .microphonePermissionRequired:
            "Enable Microphone in Settings"
        }
    }

    private var statusDotColor: Color {
        switch store.engineState {
        case .capturing: vermilionColor
        case .polishing: ceruleanColor
        case .pausedMuted, .microphonePermissionRequired: amberColor
        case .armedStandby: jadeColor
        case .cold, .prewarmingANE: secondaryInkColor
        }
    }

    private var companionSurfaceColor: Color {
        let t = isDark ? AppleDesignTokens.darkSurfaceCompanion : AppleDesignTokens.lightSurfaceCompanion
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var cardSurfaceColor: Color {
        let t = isDark ? AppleDesignTokens.darkSurfaceCard : AppleDesignTokens.lightSurfaceCard
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var hairlineColor: Color {
        if highContrast { return primaryInkColor.opacity(0.45) }
        let t = isDark ? AppleDesignTokens.darkBorderHairline : AppleDesignTokens.lightBorderHairline
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var primaryInkColor: Color {
        let t = isDark ? AppleDesignTokens.darkInkPrimary : AppleDesignTokens.lightInkPrimary
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var secondaryInkColor: Color {
        if highContrast { return primaryInkColor }
        let t = isDark ? AppleDesignTokens.darkInkSecondary : AppleDesignTokens.lightInkSecondary
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var vermilionColor: Color {
        let t = isDark ? AppleDesignTokens.darkSignalRec : AppleDesignTokens.lightSignalRec
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var amberColor: Color {
        let t = isDark ? AppleDesignTokens.darkSignalLocked : AppleDesignTokens.lightSignalLocked
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var ceruleanColor: Color {
        let t = isDark ? AppleDesignTokens.darkSignalPolish : AppleDesignTokens.lightSignalPolish
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }

    private var jadeColor: Color {
        let t = isDark ? AppleDesignTokens.darkSignalOk : AppleDesignTokens.lightSignalOk
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: t.a)
    }
}

private struct MomentumSwipeLexiconRow: View {
    let item: UserLexiconItem
    let isDark: Bool
    let reduceMotion: Bool
    let primaryInk: Color
    let secondaryInk: Color
    let surface: Color
    let hairline: Color
    let deleteTint: Color
    let onDelete: () -> Void

    @State private var offsetX: Double = 0.0
    @State private var lastDragSample: (x: Double, timeMs: Double)?

    var body: some View {
        ZStack(alignment: .trailing) {
            HStack {
                Spacer()
                Button(action: commitDelete) {
                    Image(systemName: "trash.fill")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(.white)
                        .frame(width: 56, height: 42)
                }
                .buttonStyle(.plain)
            }
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(deleteTint)
            )
            .opacity(offsetX < -4 ? 1.0 : 0.0)

            HStack(spacing: 8) {
                Text(item.spokenForm)
                    .font(.system(size: 14))
                    .foregroundStyle(secondaryInk)
                    .lineLimit(1)

                Image(systemName: "arrow.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(secondaryInk)

                Text(item.preferredForm)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(primaryInk)
                    .lineLimit(1)

                Spacer(minLength: 4)

                Text("\(item.learnedCount)x")
                    .font(.system(size: 11, weight: .medium))
                    .monospacedDigit()
                    .foregroundStyle(secondaryInk)
            }
            .padding(.horizontal, 12)
            .frame(height: 44)
            .background(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(surface)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(hairline, lineWidth: 1)
            }
            .offset(x: offsetX)
            .gesture(
                DragGesture(minimumDistance: 8)
                    .onChanged { value in
                        let rawX = Double(value.translation.width)
                        let nowMs = value.time.timeIntervalSinceReferenceDate * 1000.0
                        lastDragSample = (x: rawX, timeMs: nowMs)

                        if rawX > 0 {
                            offsetX = FluidPhysics.rubberband(delta: rawX, dimension: 64.0)
                        } else {
                            offsetX = rawX
                        }
                    }
                    .onEnded { value in
                        let endX = Double(value.translation.width)
                        let endMs = value.time.timeIntervalSinceReferenceDate * 1000.0
                        let velocityPtPerMs: Double = if let prev = lastDragSample, endMs > prev.timeMs {
                            (endX - prev.x) / max(endMs - prev.timeMs, 1.0)
                        } else {
                            Double(value.velocity.width) / 1000.0
                        }
                        lastDragSample = nil

                        if FluidPhysics.shouldCommitSwipeToDelete(
                            translationX: endX,
                            velocityXPtPerMs: velocityPtPerMs
                        ) {
                            commitDelete()
                        } else {
                            withAnimation(
                                reduceMotion
                                    ? .linear(duration: 0.1)
                                    : .spring(
                                        response: AppleDesignTokens.gestureSpringResponse,
                                        dampingFraction: AppleDesignTokens.gestureSpringDamping
                                    )
                            ) {
                                offsetX = 0
                            }
                        }
                    }
            )
        }
    }

    private func commitDelete() {
        if reduceMotion {
            onDelete()
            return
        }
        withAnimation(
            .spring(
                response: AppleDesignTokens.gestureSpringResponse,
                dampingFraction: AppleDesignTokens.gestureSpringDamping
            )
        ) {
            offsetX = -380
            onDelete()
        }
    }
}

#if !VOXFLOW_LIBRARY_BUILD
@main
@MainActor
struct VoxFlowIOSApp: App {
    @State private var store = VoxFlowAppStore()

    var body: some Scene {
        WindowGroup {
            VoxFlowCompanionView(store: store)
        }
    }
}
#endif
#endif
