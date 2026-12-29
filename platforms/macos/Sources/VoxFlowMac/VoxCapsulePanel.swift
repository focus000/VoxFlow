import AppKit
import RustCoreBridge
import SwiftUI

/// Screen placement policy for the non-activating floating HUD capsule.
public enum CapsulePlacementMode: String, CaseIterable, Sendable, Equatable {
    case bottomCenter24pt = "Bottom Center"
    case hardwareNotch = "MacBook Notch"
    case nearCaret = "Follow Caret"
}

/// Non-activating AppKit HUD window guaranteeing `NoFocusSteal` (`canBecomeKey == false`, `canBecomeMain == false`).
public final class VoxCapsulePanel: NSPanel {
    // AppKit NSPanel.nonactivatingPanel still steals key focus on click unless canBecomeKey is overridden to false.
    public override var canBecomeKey: Bool { false }
    public override var canBecomeMain: Bool { false }

    public init(contentRect: NSRect) {
        super.init(
            contentRect: contentRect,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        isFloatingPanel = true
        level = .statusBar
        hidesOnDeactivate = false
        canHide = false
        collectionBehavior = [
            .canJoinAllSpaces,
            .fullScreenAuxiliary,
            .stationary,
            .ignoresCycle
        ]
        backgroundColor = .clear
        isOpaque = false
        hasShadow = false
        ignoresMouseEvents = true
        animationBehavior = .none
    }
}

/// Manages lifecycle and ProMotion screen positioning of `VoxCapsulePanel` without ever stealing editor focus.
@MainActor
public final class VoxCapsuleWindowController {
    public let panel: VoxCapsulePanel
    public var placementMode: CapsulePlacementMode = .bottomCenter24pt

    private let hostingView: NSHostingView<VoxCapsuleHostContainer>
    private let viewModel: VoxCapsuleRenderStore

    public init(store: VoxCapsuleRenderStore) {
        self.viewModel = store
        let initialRect = NSRect(
            x: 0,
            y: 0,
            width: AppleDesignTokens.streamWidthPt + 24,
            height: AppleDesignTokens.streamHeightPt + 24
        )
        self.panel = VoxCapsulePanel(contentRect: initialRect)
        self.hostingView = NSHostingView(rootView: VoxCapsuleHostContainer(store: store))
        self.hostingView.frame = NSRect(origin: .zero, size: initialRect.size)
        self.panel.contentView = self.hostingView
    }

    public func apply(snapshot: HudCapsuleSnapshot, caretScreenRect: CGRect?) {
        viewModel.snapshot = snapshot
        let targetScreen = resolveActiveScreen(caretScreenRect: caretScreenRect)
        viewModel.isTuckedInHardwareNotch = (placementMode == .hardwareNotch) && Self.screenHasHardwareNotch(targetScreen)

        guard snapshot.visible else {
            if panel.isVisible {
                panel.orderOut(nil)
            }
            return
        }

        let targetFrame = computePanelFrame(
            for: snapshot,
            on: targetScreen,
            caretScreenRect: caretScreenRect
        )
        if panel.frame != targetFrame {
            panel.setFrame(targetFrame, display: false)
        }
        if !panel.isVisible {
            panel.orderFrontRegardless()
        }
    }

    /// Detects MacBook Pro / MacBook Air hardware camera notch via AppKit top safe-area & auxiliary menu areas.
    public static func screenHasHardwareNotch(_ screen: NSScreen?) -> Bool {
        guard let screen else { return false }
        return screen.safeAreaInsets.top > 0
            && screen.auxiliaryTopLeftArea != nil
            && screen.auxiliaryTopRightArea != nil
    }

    public func computePanelFrame(
        for snapshot: HudCapsuleSnapshot,
        on screen: NSScreen?,
        caretScreenRect: CGRect?
    ) -> NSRect {
        let hostSize = NSSize(
            width: max(CGFloat(snapshot.widthPt), AppleDesignTokens.compactWidthPt) + 24,
            height: max(CGFloat(snapshot.heightPt), AppleDesignTokens.compactHeightPt) + 24
        )
        guard let screen = screen ?? NSScreen.main ?? NSScreen.screens.first else {
            return NSRect(origin: .zero, size: hostSize)
        }

        if placementMode == .hardwareNotch,
           Self.screenHasHardwareNotch(screen),
           let leftAux = screen.auxiliaryTopLeftArea,
           let rightAux = screen.auxiliaryTopRightArea
        {
            let notchCenterX = (leftAux.maxX + rightAux.minX) * 0.5
            let originX = round(notchCenterX - hostSize.width * 0.5)
            let originY = round(screen.frame.maxY - hostSize.height)
            return NSRect(x: originX, y: originY, width: hostSize.width, height: hostSize.height)
        }

        let visible = screen.visibleFrame
        if placementMode == .nearCaret,
           let caret = caretScreenRect,
           caret.width >= 0,
           !caret.isNull,
           caret != .zero
        {
            let rawX = caret.midX - hostSize.width * 0.5
            let aboveY = caret.maxY + 8
            let belowY = caret.minY - hostSize.height - 8
            let preferredY = (aboveY + hostSize.height <= visible.maxY - 8) ? aboveY : belowY
            let clampedX = min(max(rawX, visible.minX + 12), visible.maxX - hostSize.width - 12)
            let clampedY = min(max(preferredY, visible.minY + 12), visible.maxY - hostSize.height - 12)
            return NSRect(x: round(clampedX), y: round(clampedY), width: hostSize.width, height: hostSize.height)
        }

        let centeredX = round(visible.midX - hostSize.width * 0.5)
        let bottomY = round(visible.minY + AppleDesignTokens.hudBottomOffsetPt - 12)
        return NSRect(x: centeredX, y: bottomY, width: hostSize.width, height: hostSize.height)
    }

    private func resolveActiveScreen(caretScreenRect: CGRect?) -> NSScreen? {
        if let caret = caretScreenRect, caret != .zero {
            let point = CGPoint(x: caret.midX, y: caret.midY)
            if let hit = NSScreen.screens.first(where: { NSMouseInRect(point, $0.frame, false) }) {
                return hit
            }
        }
        let mouseLocation = NSEvent.mouseLocation
        if let mouseScreen = NSScreen.screens.first(where: { NSMouseInRect(mouseLocation, $0.frame, false) }) {
            return mouseScreen
        }
        return NSScreen.main ?? NSScreen.screens.first
    }
}
