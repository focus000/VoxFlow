import AppKit
import Observation
import RustCoreBridge
import SwiftUI

/// Observable render store driving the 120Hz ProMotion SwiftUI capsule view.
@Observable
@MainActor
public final class VoxCapsuleRenderStore {
    public var snapshot: HudCapsuleSnapshot = .idle
    public var isTuckedInHardwareNotch: Bool = false

    public init() {}
}

/// AppKit `NSVisualEffectView` wrapper configured with `.hudWindow` and `.behindWindow` vibrancy.
struct HudVisualEffectBackdrop: NSViewRepresentable {
    let cornerRadius: CGFloat

    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .hudWindow
        view.blendingMode = .behindWindow
        view.state = .active
        view.wantsLayer = true
        view.layer?.cornerCurve = .continuous
        view.layer?.cornerRadius = cornerRadius
        view.layer?.masksToBounds = true
        return view
    }

    func updateNSView(_ nsView: NSVisualEffectView, context: Context) {
        nsView.layer?.cornerRadius = cornerRadius
    }
}

/// Second-order spring integrator (`stiffness: 380, damping: 28`) stepping 9 waveform bars at 120Hz ProMotion.
public struct NineBarSpringState: Sendable, Equatable {
    public var positions: [Double] = Array(repeating: 0.08, count: 9)
    public var velocities: [Double] = Array(repeating: 0.0, count: 9)
    public var lastTimestamp: TimeInterval?

    public mutating func step(
        targets: [CGFloat],
        now: TimeInterval,
        reduceMotion: Bool
    ) -> [CGFloat] {
        guard targets.count == 9 else {
            return positions.map { CGFloat($0) }
        }
        if reduceMotion {
            for idx in 0..<9 {
                positions[idx] = Double(targets[idx])
                velocities[idx] = 0.0
            }
            lastTimestamp = now
            return targets
        }

        let rawDT = lastTimestamp.map { now - $0 } ?? (1.0 / 120.0)
        lastTimestamp = now
        let dt = min(max(rawDT, 1.0 / 240.0), 1.0 / 30.0)
        let substeps = 2
        let subDT = dt / Double(substeps)
        let k = AppleDesignTokens.waveformSpringStiffness
        let c = AppleDesignTokens.waveformSpringDamping

        for idx in 0..<9 {
            let target = Double(min(1.0, max(0.08, targets[idx])))
            var x = positions[idx]
            var v = velocities[idx]
            for _ in 0..<substeps {
                let accel = -k * (x - target) - c * v
                v += accel * subDT
                x += v * subDT
            }
            positions[idx] = min(1.0, max(0.05, x))
            velocities[idx] = v
        }
        return positions.map { CGFloat($0) }
    }
}

/// Host container aligning the capsule inside its shadow-padded transparent panel.
public struct VoxCapsuleHostContainer: View {
    public let store: VoxCapsuleRenderStore

    public init(store: VoxCapsuleRenderStore) {
        self.store = store
    }

    public var body: some View {
        ZStack(alignment: store.isTuckedInHardwareNotch ? .top : .bottom) {
            Color.clear
            if store.snapshot.visible {
                VoxCapsuleView(
                    snapshot: store.snapshot,
                    isNotchAnchored: store.isTuckedInHardwareNotch
                )
                .padding(.horizontal, 12)
                .padding(.vertical, store.isTuckedInHardwareNotch ? 0 : 12)
                .transition(
                    .scale(scale: AppleDesignTokens.scaleEnterFrom)
                        .combined(with: .opacity)
                )
            }
        }
    }
}

/// 120Hz ProMotion non-activating waveform & rolling ghost-text HUD capsule.
public struct VoxCapsuleView: View {
    public let snapshot: HudCapsuleSnapshot
    public let isNotchAnchored: Bool

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.colorSchemeContrast) private var colorSchemeContrast
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiateWithoutColor

    @State private var springState = NineBarSpringState()
    @State private var displayedSpringHeights: [CGFloat] = Array(repeating: 0.08, count: 9)

    public init(snapshot: HudCapsuleSnapshot, isNotchAnchored: Bool = false) {
        self.snapshot = snapshot
        self.isNotchAnchored = isNotchAnchored
    }

    private var palette: VoxResolvedPalette {
        AppleDesignTokens.palette(
            colorScheme: colorScheme,
            reduceTransparency: reduceTransparency,
            increasedContrast: colorSchemeContrast == .increased
        )
    }

    private var cornerRadius: CGFloat {
        isNotchAnchored ? 16 : CGFloat(max(snapshot.cornerRadiusPt, 20))
    }

    private var isPolishing: Bool {
        snapshot.state == .polishing
    }

    private var showGhostTranscript: Bool {
        snapshot.geometry == .ghost380x88 && !snapshot.ghostText.isEmpty
    }

    public var body: some View {
        let currentPalette = palette
        let signalVisual = AppleDesignTokens.signalColors(for: snapshot.signal, in: currentPalette)
        let squircle = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)

        VStack(alignment: .leading, spacing: showGhostTranscript ? 6 : 0) {
            HStack(spacing: 8) {
                signalIndicator(signalVisual: signalVisual, palette: currentPalette)
                    .fixedSize()

                ProMotionWaveformCanvas(
                    bars: snapshot.bars,
                    rmsDBFS: snapshot.rmsDBFS.rawValue,
                    accentColor: signalVisual.primary.swiftUIColor,
                    reduceMotion: reduceMotion
                )
                .frame(width: 48, height: 18)
                .fixedSize()

                if !snapshot.badgeLabel.isEmpty {
                    Text(snapshot.badgeLabel)
                        .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium))
                        .tracking(AppleDesignTokens.microTrackingPt)
                        .foregroundStyle(currentPalette.inkSecondary.swiftUIColor)
                        .lineLimit(1)
                        .fixedSize()
                }

                Spacer(minLength: 4)

                if snapshot.secureLock {
                    Image(systemName: "lock.shield.fill")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(currentPalette.signalLocked.swiftUIColor)
                        .accessibilityLabel("Secure field protected")
                        .fixedSize()
                }

                Text(snapshot.elapsedLabel)
                    .font(.system(size: AppleDesignTokens.microFontSizePt, weight: .medium).monospacedDigit())
                    .tracking(AppleDesignTokens.microTrackingPt)
                    .foregroundStyle(currentPalette.inkSecondary.swiftUIColor)
                    .lineLimit(1)
                    .fixedSize()
            }

            if showGhostTranscript {
                ghostTranscriptBlock(palette: currentPalette)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, showGhostTranscript ? 10 : 9)
        .frame(
            width: CGFloat(max(snapshot.widthPt, 176)),
            height: CGFloat(max(snapshot.heightPt, 40))
        )
        .background {
            ZStack {
                if !reduceTransparency {
                    HudVisualEffectBackdrop(cornerRadius: cornerRadius)
                }
                squircle.fill(currentPalette.surfaceHud.swiftUIColor)
            }
        }
        .clipShape(squircle)
        .overlay {
            squircle
                .strokeBorder(currentPalette.borderSpecular.swiftUIColor, lineWidth: 0.5)
                .blendMode(.plusLighter)
        }
        .overlay {
            squircle
                .strokeBorder(currentPalette.borderHairline.swiftUIColor, lineWidth: 1.0)
        }
        .shadow(
            color: Color.black.opacity(colorScheme == .dark ? 0.44 : 0.14),
            radius: isNotchAnchored ? 8 : 16,
            x: 0,
            y: isNotchAnchored ? 4 : 8
        )
        .animation(
            reduceMotion ? nil : AppleDesignTokens.fluidSpringDefault,
            value: snapshot.geometry
        )
    }

    @ViewBuilder
    private func signalIndicator(
        signalVisual: (primary: SRGBAColor, soft: SRGBAColor, symbolName: String),
        palette: VoxResolvedPalette
    ) -> some View {
        ZStack {
            Circle()
                .fill(signalVisual.soft.swiftUIColor)
                .frame(width: 18, height: 18)

            if differentiateWithoutColor || snapshot.triggerMode != .pushToTalk || snapshot.state == .polishing {
                Image(systemName: signalVisual.symbolName)
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(signalVisual.primary.swiftUIColor)
            } else {
                Circle()
                    .fill(signalVisual.primary.swiftUIColor)
                    .frame(width: 7, height: 7)
            }
        }
    }

    @ViewBuilder
    private func ghostTranscriptBlock(palette: VoxResolvedPalette) -> some View {
        let tailText = snapshot.tailPinnedGhostText(maxGraphemes: 140)
        let blurAmount: CGFloat = (isPolishing && !reduceMotion)
            ? AppleDesignTokens.polishBlurRadiusPt
            : 0.0

        Text(tailText)
            .font(.system(size: AppleDesignTokens.hudFontSizePt, weight: .regular))
            .lineSpacing(AppleDesignTokens.hudLineSpacingPt)
            .foregroundStyle(palette.inkPrimary.swiftUIColor)
            .lineLimit(2)
            .truncationMode(.head)
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            .blur(radius: blurAmount)
            .opacity(isPolishing ? 0.86 : 1.0)
            .animation(
                reduceMotion ? nil : .easeOut(duration: AppleDesignTokens.polishCrossfadeSeconds),
                value: isPolishing
            )
            .mask {
                if snapshot.ghostHasTopFade {
                    LinearGradient(
                        stops: [
                            .init(color: .clear, location: 0.0),
                            .init(color: .black, location: 0.34),
                            .init(color: .black, location: 1.0)
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                } else {
                    Color.black
                }
            }
    }
}

/// Dedicated 120Hz `TimelineView(.animation)` + `Canvas` rendering 9 spring-damped perceptual bars.
struct ProMotionWaveformCanvas: View {
    let bars: [Float]
    let rmsDBFS: Float
    let accentColor: Color
    let reduceMotion: Bool

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 120.0, paused: reduceMotion)) { timeline in
            Canvas { context, size in
                let barCount = 9
                let barWidth: CGFloat = 3.0
                let totalBarsWidth = CGFloat(barCount) * barWidth
                let spacing = max(1.5, (size.width - totalBarsWidth) / CGFloat(barCount - 1))
                let phase = reduceMotion ? 0.0 : timeline.date.timeIntervalSinceReferenceDate * 9.5

                for idx in 0..<barCount {
                    let rawEnergy = idx < bars.count ? bars[idx] : 0.0
                    let target = AppleDesignTokens.perceptualBarHeight(barEnergy: rawEnergy, rmsDBFS: rmsDBFS)
                    let microWave = reduceMotion ? 0.0 : CGFloat(sin(phase + Double(idx) * 0.65)) * 0.035 * target
                    let normalized = min(1.0, max(0.12, target + microWave))
                    let barHeight = max(3.0, normalized * size.height)
                    let x = CGFloat(idx) * (barWidth + spacing)
                    let y = (size.height - barHeight) * 0.5
                    let rect = CGRect(x: x, y: y, width: barWidth, height: barHeight)
                    let path = Path(roundedRect: rect, cornerRadius: barWidth * 0.5)
                    context.fill(path, with: .color(accentColor.opacity(Double(0.55 + 0.45 * normalized))))
                }
            }
        }
    }
}
