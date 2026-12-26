import AppKit
import RustCoreBridge
import SwiftUI

/// RGBA color value defined directly from `ui/tokens/apple-tokens.json` sRGB floats.
public struct SRGBAColor: Sendable, Equatable {
    public let red: Double
    public let green: Double
    public let blue: Double
    public let alpha: Double

    public init(_ red: Double, _ green: Double, _ blue: Double, _ alpha: Double = 1.0) {
        self.red = red
        self.green = green
        self.blue = blue
        self.alpha = alpha
    }

    public var swiftUIColor: Color {
        Color(.sRGB, red: red, green: green, blue: blue, opacity: alpha)
    }

    public var nsColor: NSColor {
        NSColor(srgbRed: red, green: green, blue: blue, alpha: alpha)
    }
}

/// Resolved semantic palette for a concrete Light/Dark + Accessibility environment combination.
public struct VoxResolvedPalette: Sendable, Equatable {
    public let surfaceHud: SRGBAColor
    public let surfaceHudElevated: SRGBAColor
    public let surfaceCompanion: SRGBAColor
    public let surfaceCard: SRGBAColor
    public let borderHairline: SRGBAColor
    public let borderSpecular: SRGBAColor
    public let inkPrimary: SRGBAColor
    public let inkSecondary: SRGBAColor
    public let inkGhost: SRGBAColor
    public let signalRec: SRGBAColor
    public let signalRecSoft: SRGBAColor
    public let signalLocked: SRGBAColor
    public let signalLockedSoft: SRGBAColor
    public let signalPolish: SRGBAColor
    public let signalPolishSoft: SRGBAColor
    public let signalOk: SRGBAColor
    public let signalOkSoft: SRGBAColor
}

/// Canonical Apple macOS 15+ design tokens synchronized 1:1 with `ui/tokens/apple-tokens.json`.
public enum AppleDesignTokens {
    public static let hudCornerRadiusPt: CGFloat = 20
    public static let hudBottomOffsetPt: CGFloat = 24
    public static let compactWidthPt: CGFloat = 176
    public static let compactHeightPt: CGFloat = 40
    public static let latchedWidthPt: CGFloat = 212
    public static let streamWidthPt: CGFloat = 380
    public static let streamHeightPt: CGFloat = 88

    public static let microFontSizePt: CGFloat = 11
    public static let hudFontSizePt: CGFloat = 14
    public static let bodyFontSizePt: CGFloat = 15
    public static let titleFontSizePt: CGFloat = 22

    public static let microTrackingPt: CGFloat = 11 * 0.015
    public static let titleTrackingPt: CGFloat = 22 * -0.02
    public static let hudLineSpacingPt: CGFloat = 14 * (1.38 - 1.0)

    public static let scaleEnterFrom: CGFloat = 0.96
    public static let scalePressActive: CGFloat = 0.97
    public static let polishCrossfadeSeconds: Double = 0.11
    public static let polishBlurRadiusPt: CGFloat = 1.5

    public static let waveformSpringStiffness: Double = 380.0
    public static let waveformSpringDamping: Double = 28.0

    public static var fluidSpringDefault: Animation {
        .spring(response: 0.32, dampingFraction: 1.0)
    }

    public static func enterAnimation(reduceMotion: Bool) -> Animation {
        let duration = reduceMotion ? 0.12 : 0.16
        return .timingCurve(0.23, 1.0, 0.32, 1.0, duration: duration)
    }

    public static func exitAnimation(reduceMotion: Bool) -> Animation {
        let duration = reduceMotion ? 0.10 : 0.12
        return .timingCurve(0.23, 1.0, 0.32, 1.0, duration: duration)
    }

    public static func palette(
        colorScheme: ColorScheme,
        reduceTransparency: Bool,
        increasedContrast: Bool
    ) -> VoxResolvedPalette {
        let isDark = (colorScheme == .dark)

        let hudSurface: SRGBAColor
        if reduceTransparency {
            hudSurface = isDark
                ? SRGBAColor(0.1056, 0.1152, 0.1344, 1.0)
                : SRGBAColor(0.9648, 0.9616, 0.9552, 1.0)
        } else {
            hudSurface = isDark
                ? SRGBAColor(0.0968, 0.1056, 0.1232, 0.76)
                : SRGBAColor(0.9742, 0.9714, 0.9658, 0.78)
        }

        let primaryInk = isDark
            ? SRGBAColor(0.9560, 0.9520, 0.9440, 1.0)
            : SRGBAColor(0.0946, 0.1049, 0.1254, 1.0)

        let baseSecondaryInk = isDark
            ? SRGBAColor(0.8344, 0.8248, 0.8056, 0.74)
            : SRGBAColor(0.2160, 0.2320, 0.2640, 0.72)

        let baseHairline = isDark
            ? SRGBAColor(1.0, 1.0, 1.0, 0.12)
            : SRGBAColor(0.1080, 0.1160, 0.1320, 0.09)

        let resolvedSecondary = increasedContrast ? primaryInk : baseSecondaryInk
        let resolvedHairline = increasedContrast ? primaryInk : baseHairline

        if isDark {
            return VoxResolvedPalette(
                surfaceHud: hudSurface,
                surfaceHudElevated: SRGBAColor(0.1320, 0.1440, 0.1680, 0.88),
                surfaceCompanion: SRGBAColor(0.0783, 0.0861, 0.1017, 1.0),
                surfaceCard: SRGBAColor(0.1144, 0.1248, 0.1456, 1.0),
                borderHairline: resolvedHairline,
                borderSpecular: SRGBAColor(1.0, 1.0, 1.0, 0.16),
                inkPrimary: primaryInk,
                inkSecondary: resolvedSecondary,
                inkGhost: increasedContrast ? primaryInk : SRGBAColor(0.7368, 0.7256, 0.7032, 0.50),
                signalRec: SRGBAColor(0.9600, 0.3360, 0.2400, 1.0),
                signalRecSoft: SRGBAColor(0.9600, 0.3360, 0.2400, 0.18),
                signalLocked: SRGBAColor(0.9736, 0.6427, 0.1464, 1.0),
                signalLockedSoft: SRGBAColor(0.9736, 0.6427, 0.1464, 0.18),
                signalPolish: SRGBAColor(0.2188, 0.7245, 0.9412, 1.0),
                signalPolishSoft: SRGBAColor(0.2188, 0.7245, 0.9412, 0.18),
                signalOk: SRGBAColor(0.1632, 0.7968, 0.5011, 1.0),
                signalOkSoft: SRGBAColor(0.1632, 0.7968, 0.5011, 0.18)
            )
        } else {
            return VoxResolvedPalette(
                surfaceHud: hudSurface,
                surfaceHudElevated: SRGBAColor(0.9472, 0.9424, 0.9328, 0.88),
                surfaceCompanion: SRGBAColor(0.9830, 0.9810, 0.9770, 1.0),
                surfaceCard: SRGBAColor(1.0, 1.0, 1.0, 1.0),
                borderHairline: resolvedHairline,
                borderSpecular: SRGBAColor(1.0, 1.0, 1.0, 0.65),
                inkPrimary: primaryInk,
                inkSecondary: resolvedSecondary,
                inkGhost: increasedContrast ? primaryInk : SRGBAColor(0.2520, 0.2707, 0.3080, 0.52),
                signalRec: SRGBAColor(0.9280, 0.2728, 0.1720, 1.0),
                signalRecSoft: SRGBAColor(0.9280, 0.2728, 0.1720, 0.14),
                signalLocked: SRGBAColor(0.9500, 0.5600, 0.0500, 1.0),
                signalLockedSoft: SRGBAColor(0.9500, 0.5600, 0.0500, 0.15),
                signalPolish: SRGBAColor(0.0968, 0.5773, 0.7832, 1.0),
                signalPolishSoft: SRGBAColor(0.0968, 0.5773, 0.7832, 0.15),
                signalOk: SRGBAColor(0.1444, 0.6156, 0.3957, 1.0),
                signalOkSoft: SRGBAColor(0.1444, 0.6156, 0.3957, 0.14)
            )
        }
    }

    public static func signalColors(
        for signal: VoxHudSignalTag,
        in palette: VoxResolvedPalette
    ) -> (primary: SRGBAColor, soft: SRGBAColor, symbolName: String) {
        switch signal {
        case .hidden:
            return (palette.inkGhost, palette.surfaceHudElevated, "circle")
        case .recordingVermilion:
            return (palette.signalRec, palette.signalRecSoft, "record.circle.fill")
        case .latchedAmber:
            return (palette.signalLocked, palette.signalLockedSoft, "lock.open.rotation")
        case .polishingCerulean:
            return (palette.signalPolish, palette.signalPolishSoft, "waveform.badge.magnifyingglass")
        case .readyJade:
            return (palette.signalOk, palette.signalOkSoft, "checkmark.circle.fill")
        case .alertAmber:
            return (palette.signalLocked, palette.signalLockedSoft, "exclamationmark.triangle.fill")
        }
    }

    /// Maps logarithmic microphone dBFS (`[-50, -6]`) into `[0.08, 1.0]` perceptual bar height (`break-ui` #7 & #8).
    public static func perceptualBarHeight(barEnergy: Float, rmsDBFS: Float) -> CGFloat {
        let clampedBar = min(1.0, max(0.0, barEnergy))
        let normalizedDB = min(1.0, max(0.0, (rmsDBFS - (-50.0)) / 44.0))
        let combined = max(clampedBar, normalizedDB * 0.45)
        return CGFloat(min(1.0, max(0.08, combined)))
    }
}
