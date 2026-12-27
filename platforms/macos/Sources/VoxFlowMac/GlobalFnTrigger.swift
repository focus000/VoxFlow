import AppKit
@preconcurrency import Carbon.HIToolbox
import Foundation
import RustCoreBridge

private final class TriggerCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var monitors: [Any] = []

    func setMonitors(_ newMonitors: [Any]) {
        lock.lock()
        let old = monitors
        monitors = newMonitors
        lock.unlock()
        for monitor in old {
            NSEvent.removeMonitor(monitor)
        }
    }

    func stopAll() {
        setMonitors([])
    }
}

/// Global and local `NSEvent` `.flagsChanged` (`Fn`/Globe `63`/`179` and `Right Option` `61`) and `.keyDown` (`Esc`, `Enter`, `⌘Z`) voice trigger.
@MainActor
public final class GlobalFnTrigger {
    public static let doubleTapWindowMillis: UInt64 = 300

    private let cleanup = TriggerCleanupBox()

    private var isPhysicalTriggerDown: Bool = false
    private var lastTapReleaseMillis: MonotonicMillis = MonotonicMillis(0)
    private var lastTriggerDownMillis: MonotonicMillis = MonotonicMillis(0)

    public var onTriggerDown: (@MainActor (_ now: MonotonicMillis) -> Void)?
    public var onTriggerUp: (@MainActor (_ now: MonotonicMillis) -> Void)?
    public var onDoubleTap: (@MainActor (_ now: MonotonicMillis) -> Void)?
    public var onEscapePressed: (@MainActor (_ now: MonotonicMillis) -> Bool)?
    public var onEnterPressed: (@MainActor (_ now: MonotonicMillis) -> Bool)?
    public var onUndoShortcutPressed: (@MainActor (_ now: MonotonicMillis) -> Bool)?

    public init() {}

    deinit {
        cleanup.stopAll()
    }

    public func start() {
        installNSEventMonitors()
    }

    public func stop() {
        cleanup.stopAll()
        isPhysicalTriggerDown = false
    }

    /// Processes a physical `Fn`/Globe or `Right Option` press/release edge idempotently at `0 ms`.
    public func handlePhysicalTriggerEdge(pressed: Bool, at now: MonotonicMillis = .now()) {
        if pressed {
            guard !isPhysicalTriggerDown else { return }
            isPhysicalTriggerDown = true
            let sinceLastRelease = now.rawValue >= lastTapReleaseMillis.rawValue
                ? (now.rawValue - lastTapReleaseMillis.rawValue)
                : UInt64.max
            lastTriggerDownMillis = now

            if lastTapReleaseMillis.rawValue > 0 && sinceLastRelease <= Self.doubleTapWindowMillis {
                lastTapReleaseMillis = MonotonicMillis(0)
                onDoubleTap?(now)
            } else {
                onTriggerDown?(now)
            }
        } else {
            guard isPhysicalTriggerDown else { return }
            isPhysicalTriggerDown = false
            let holdDuration = now.rawValue >= lastTriggerDownMillis.rawValue
                ? (now.rawValue - lastTriggerDownMillis.rawValue)
                : 0
            if holdDuration < 220 {
                lastTapReleaseMillis = now
            } else {
                lastTapReleaseMillis = MonotonicMillis(0)
            }
            onTriggerUp?(now)
        }
    }

    private func installNSEventMonitors() {
        var installed: [Any] = []

        if let globalFlags = NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged, handler: { [weak self] event in
            MainActor.assumeIsolated {
                self?.processFlagsChangedEvent(event)
            }
        }) {
            installed.append(globalFlags)
        }

        if let localFlags = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged, handler: { [weak self] event in
            MainActor.assumeIsolated {
                self?.processFlagsChangedEvent(event)
            }
            return event
        }) {
            installed.append(localFlags)
        }

        if let globalKey = NSEvent.addGlobalMonitorForEvents(matching: .keyDown, handler: { [weak self] event in
            MainActor.assumeIsolated {
                _ = self?.processSpecialKeyEvent(event)
            }
        }) {
            installed.append(globalKey)
        }

        if let localKey = NSEvent.addLocalMonitorForEvents(matching: .keyDown, handler: { [weak self] event in
            let consumed = MainActor.assumeIsolated {
                self?.processSpecialKeyEvent(event) ?? false
            }
            return consumed ? nil : event
        }) {
            installed.append(localKey)
        }

        cleanup.setMonitors(installed)
    }

    private func processFlagsChangedEvent(_ event: NSEvent) {
        let keyCode = Int(event.keyCode)
        if keyCode == kVK_Function || keyCode == 179 {
            let fnActive = event.modifierFlags.contains(.function)
            handlePhysicalTriggerEdge(pressed: fnActive, at: .now())
        } else if keyCode == kVK_RightOption {
            let rightAltActive = event.modifierFlags.contains(.option)
            handlePhysicalTriggerEdge(pressed: rightAltActive, at: .now())
        }
    }

    public func processSpecialKeyEvent(_ event: NSEvent) -> Bool {
        let now = MonotonicMillis.now()
        let keyCode = Int(event.keyCode)
        let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)

        if keyCode == kVK_Escape {
            return onEscapePressed?(now) ?? false
        }
        if keyCode == kVK_Return || keyCode == kVK_ANSI_KeypadEnter {
            return onEnterPressed?(now) ?? false
        }
        if keyCode == kVK_ANSI_Z && modifiers == .command {
            return onUndoShortcutPressed?(now) ?? false
        }
        return false
    }
}
