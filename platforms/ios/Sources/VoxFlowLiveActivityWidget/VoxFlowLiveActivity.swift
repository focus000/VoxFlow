import Foundation
import VoxFlowSharedIPC

#if canImport(ActivityKit) && canImport(WidgetKit) && canImport(SwiftUI) && os(iOS)
@preconcurrency import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

/// `ActivityKit` Dynamic Island and Lock Screen Live Activity widget (`dampingRatio: 0.85, response: 0.35s`).
@available(iOS 18.0, *)
public struct VoxFlowLiveActivityWidget: Widget {
    public init() {}

    public var body: some WidgetConfiguration {
        ActivityConfiguration(for: VoxFlowActivityAttributes.self) { context in
            LockScreenLiveActivityView(state: context.state)
                .activityBackgroundTint(
                    Color(
                        .sRGB,
                        red: AppleDesignTokens.darkSurfaceHudReducedTransparency.r,
                        green: AppleDesignTokens.darkSurfaceHudReducedTransparency.g,
                        blue: AppleDesignTokens.darkSurfaceHudReducedTransparency.b,
                        opacity: 0.94
                    )
                )
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    HStack(spacing: 6) {
                        Text(context.state.contextProfile.badgeTitle)
                            .font(.system(size: AppleDesignTokens.microFontPt, weight: .semibold))
                            .tracking(0.16)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(
                                Capsule(style: .continuous)
                                    .fill(Color.white.opacity(0.12))
                            )
                            .foregroundStyle(.white)

                        Text(context.state.formattedElapsed)
                            .font(.system(size: 12, weight: .medium))
                            .monospacedDigit()
                            .foregroundStyle(Color.white.opacity(0.74))
                    }
                }

                DynamicIslandExpandedRegion(.trailing) {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(islandAccentColor(for: context.state))
                            .frame(width: 7, height: 7)
                        Text(statusLabel(for: context.state))
                            .font(.system(size: AppleDesignTokens.microFontPt, weight: .semibold))
                            .foregroundStyle(.white)
                    }
                }

                DynamicIslandExpandedRegion(.center) {
                    IslandNineBarWaveform(
                        bars: context.state.bars,
                        isMuted: context.state.isMicMuted,
                        tint: islandAccentColor(for: context.state)
                    )
                    .frame(height: 30)
                    .animation(
                        .spring(
                            response: AppleDesignTokens.dynamicIslandSpringResponse,
                            dampingFraction: AppleDesignTokens.dynamicIslandSpringDamping
                        ),
                        value: context.state.bars
                    )
                }

                DynamicIslandExpandedRegion(.bottom) {
                    HStack(spacing: 10) {
                        Button(intent: VoxFlowToggleMuteIntent()) {
                            HStack(spacing: 6) {
                                Image(systemName: context.state.isMicMuted ? "mic.fill" : "pause.fill")
                                    .font(.system(size: 12, weight: .semibold))
                                Text(context.state.isMicMuted ? "Resume Mic" : "Pause Mic")
                                    .font(.system(size: 13, weight: .semibold))
                            }
                            .frame(maxWidth: .infinity)
                            .frame(height: 34)
                            .background(
                                Capsule(style: .continuous)
                                    .fill(Color.white.opacity(0.14))
                            )
                            .foregroundStyle(.white)
                        }
                        .buttonStyle(.plain)

                        Button(intent: VoxFlowEndSessionIntent()) {
                            HStack(spacing: 6) {
                                Image(systemName: "xmark.circle.fill")
                                    .font(.system(size: 12, weight: .semibold))
                                Text("End Session")
                                    .font(.system(size: 13, weight: .semibold))
                            }
                            .frame(maxWidth: .infinity)
                            .frame(height: 34)
                            .background(
                                Capsule(style: .continuous)
                                    .fill(vermilionColor.opacity(0.24))
                            )
                            .foregroundStyle(vermilionColor)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.top, 4)
                }
            } compactLeading: {
                CompactTwoBarIndicator(
                    state: context.state,
                    tint: islandAccentColor(for: context.state)
                )
                .animation(
                    .spring(
                        response: AppleDesignTokens.dynamicIslandSpringResponse,
                        dampingFraction: AppleDesignTokens.dynamicIslandSpringDamping
                    ),
                    value: context.state.bars
                )
            } compactTrailing: {
                Button(intent: VoxFlowToggleMuteIntent()) {
                    Image(systemName: context.state.isMicMuted ? "mic.slash.fill" : "pause.circle.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(context.state.isMicMuted ? amberColor : Color.white.opacity(0.86))
                }
                .buttonStyle(.plain)
            } minimal: {
                CompactTwoBarIndicator(
                    state: context.state,
                    tint: islandAccentColor(for: context.state)
                )
            }
        }
    }

    private func statusLabel(for state: VoxFlowLiveActivityState) -> String {
        if state.isMicMuted { return "Paused" }
        switch state.phase {
        case .capturing:
            return state.triggerMode == .handsFreeLocked ? "Locked" : "Live"
        case .polishing, .injecting:
            return "Refining"
        default:
            return "Standby"
        }
    }

    private func islandAccentColor(for state: VoxFlowLiveActivityState) -> Color {
        if state.isMicMuted { return amberColor }
        switch state.phase {
        case .capturing:
            return state.triggerMode == .handsFreeLocked ? amberColor : vermilionColor
        case .polishing, .injecting:
            return ceruleanColor
        default:
            return jadeColor
        }
    }

    private var vermilionColor: Color {
        let t = AppleDesignTokens.darkSignalRec
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: 1.0)
    }

    private var amberColor: Color {
        let t = AppleDesignTokens.darkSignalLocked
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: 1.0)
    }

    private var ceruleanColor: Color {
        let t = AppleDesignTokens.darkSignalPolish
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: 1.0)
    }

    private var jadeColor: Color {
        let t = AppleDesignTokens.darkSignalOk
        return Color(.sRGB, red: t.r, green: t.g, blue: t.b, opacity: 1.0)
    }
}

@available(iOS 18.0, *)
private struct CompactTwoBarIndicator: View {
    let state: VoxFlowLiveActivityState
    let tint: Color

    var body: some View {
        if !state.isCapturingSpeech {
            Circle()
                .fill(state.isMicMuted ? tint : Color.white.opacity(0.45))
                .frame(width: 7, height: 7)
                .padding(.horizontal, 4)
        } else {
            let pair = state.bars.compactLeadingPair
            HStack(spacing: 3) {
                RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                    .fill(tint)
                    .frame(width: 3, height: max(5, CGFloat(pair.leading) * 16))
                RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                    .fill(tint)
                    .frame(width: 3, height: max(5, CGFloat(pair.trailing) * 16))
            }
            .frame(width: 16, height: 18)
        }
    }
}

@available(iOS 18.0, *)
private struct IslandNineBarWaveform: View {
    let bars: NineBarVector
    let isMuted: Bool
    let tint: Color

    var body: some View {
        HStack(spacing: 4) {
            ForEach(0..<9, id: \.self) { idx in
                let amp = isMuted ? Float(0.08) : max(bars[idx], 0.08)
                RoundedRectangle(cornerRadius: 2, style: .continuous)
                    .fill(tint.opacity(isMuted ? 0.38 : 1.0))
                    .frame(width: 3.5, height: max(4, CGFloat(amp) * 26))
            }
        }
    }
}

@available(iOS 18.0, *)
private struct LockScreenLiveActivityView: View {
    let state: VoxFlowLiveActivityState

    var body: some View {
        HStack(spacing: 12) {
            IslandNineBarWaveform(
                bars: state.bars,
                isMuted: state.isMicMuted,
                tint: Color(
                    .sRGB,
                    red: AppleDesignTokens.darkSignalRec.r,
                    green: AppleDesignTokens.darkSignalRec.g,
                    blue: AppleDesignTokens.darkSignalRec.b,
                    opacity: 1.0
                )
            )
            .frame(width: 76, height: 28)

            VStack(alignment: .leading, spacing: 2) {
                Text(state.isMicMuted ? "VoxFlow Mic Paused" : "VoxFlow Voice Ready")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(.white)
                Text("\(state.contextProfile.badgeTitle) · \(state.formattedElapsed)")
                    .font(.system(size: 12, weight: .regular))
                    .monospacedDigit()
                    .foregroundStyle(Color.white.opacity(0.72))
            }

            Spacer(minLength: 8)

            Button(intent: VoxFlowToggleMuteIntent()) {
                Text(state.isMicMuted ? "Resume" : "Pause")
                    .font(.system(size: 12, weight: .semibold))
                    .padding(.horizontal, 12)
                    .frame(height: 30)
                    .background(Capsule(style: .continuous).fill(Color.white.opacity(0.16)))
                    .foregroundStyle(.white)
            }
            .buttonStyle(.plain)

            Button(intent: VoxFlowEndSessionIntent()) {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .bold))
                    .frame(width: 30, height: 30)
                    .background(Circle().fill(Color.white.opacity(0.14)))
                    .foregroundStyle(.white)
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }
}
#endif
