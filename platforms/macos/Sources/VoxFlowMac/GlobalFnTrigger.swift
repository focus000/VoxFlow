import AppKit
@preconcurrency import Carbon.HIToolbox
import Foundation
@preconcurrency import IOKit.hid
import RustCoreBridge
import os

private final class TriggerCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var hidManager: IOHIDManager?
    private var monitors: [Any] = []

    var hasHIDManager: Bool {
        lock.lock()
        defer { lock.unlock() }
        return hidManager != nil
    }

    func setHIDManager(_ manager: IOHIDManager?) {
        lock.lock()
        let old = hidManager
        hidManager = manager
        lock.unlock()
        if let old {
            IOHIDManagerClose(old, IOOptionBits(kIOHIDOptionsTypeNone))
        }
    }

    func setMonitors(_ newMonitors: [Any]) {
        lock.lock()
        let old = monitors
        monitors = newMonitors
        lock.unlock()
        for monitor in old {
            NSEvent.removeMonitor(monitor)
        }
    }

    func stopAll(unscheduleFromMainRunLoop: Bool) {
        lock.lock()
        let oldManager = hidManager
        let oldMonitors = monitors
        hidManager = nil
        monitors = []
        lock.unlock()

        if let oldManager {
            if unscheduleFromMainRunLoop {
                IOHIDManagerUnscheduleFromRunLoop(
                    oldManager,
                    CFRunLoopGetMain(),
                    CFRunLoopMode.commonModes.rawValue
                )
            }
            IOHIDManagerClose(oldManager, IOOptionBits(kIOHIDOptionsTypeNone))
        }
        for monitor in oldMonitors {
            NSEvent.removeMonitor(monitor)
        }
    }
}

/// Dual-path global `Fn`/Globe (`IOHIDManager` `0x00FF` / `0x0003` + `NSEvent` monitors) and `Right Option` voice trigger.
@MainActor
public final class GlobalFnTrigger {
    public static let appleVendorUsagePage: UInt32 = 0x00FF
    public static let appleFnGlobeUsage: UInt32 = 0x0003
    public static let doubleTapWindowMillis: UInt64 = 300

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "GlobalFnTrigger")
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
        cleanup.stopAll(unscheduleFromMainRunLoop: false)
    }

    public func start() {
        installIOHIDFnGlobeMonitor()
        installNSEventMonitors()
    }

    public func stop() {
        cleanup.stopAll(unscheduleFromMainRunLoop: true)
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

    // Apple keyboards report Fn/Globe on HID Vendor Usage Page 0x00FF, Usage 0x0003.
    private func installIOHIDFnGlobeMonitor() {
        guard !cleanup.hasHIDManager else { return }
        let manager = IOHIDManagerCreate(kCFAllocatorDefault, IOOptionBits(kIOHIDOptionsTypeNone))

        let keyboardMatch: [String: Any] = [
            kIOHIDDeviceUsagePageKey as String: kHIDPage_GenericDesktop,
            kIOHIDDeviceUsageKey as String: kHIDUsage_GD_Keyboard
        ]
        let appleVendorTopCaseMatch: [String: Any] = [
            kIOHIDDeviceUsagePageKey as String: Int(Self.appleVendorUsagePage),
            kIOHIDDeviceUsageKey as String: Int(Self.appleFnGlobeUsage)
        ]
        IOHIDManagerSetDeviceMatchingMultiple(manager, [keyboardMatch, appleVendorTopCaseMatch] as CFArray)

        let selfPtr = Unmanaged.passUnretained(self).toOpaque()
        let callback: IOHIDValueCallback = { context, _, _, value in
            guard let context else { return }
            let element = IOHIDValueGetElement(value)
            let usagePage = IOHIDElementGetUsagePage(element)
            let usage = IOHIDElementGetUsage(element)
            guard usagePage == GlobalFnTrigger.appleVendorUsagePage,
                  usage == GlobalFnTrigger.appleFnGlobeUsage
            else {
                return
            }
            let pressed = IOHIDValueGetIntegerValue(value) != 0
            let now = MonotonicMillis.now()
            let trigger = Unmanaged<GlobalFnTrigger>.fromOpaque(context).takeUnretainedValue()
            if Thread.isMainThread {
                MainActor.assumeIsolated {
                    trigger.handlePhysicalTriggerEdge(pressed: pressed, at: now)
                }
            } else {
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        trigger.handlePhysicalTriggerEdge(pressed: pressed, at: now)
                    }
                }
            }
        }

        IOHIDManagerRegisterInputValueCallback(manager, callback, selfPtr)
        IOHIDManagerScheduleWithRunLoop(
            manager,
            CFRunLoopGetMain(),
            CFRunLoopMode.commonModes.rawValue
        )
        let openResult = IOHIDManagerOpen(manager, IOOptionBits(kIOHIDOptionsTypeNone))
        if openResult == kIOReturnSuccess {
            cleanup.setHIDManager(manager)
        } else {
            logger.info("IOHIDManager open returned \(openResult, privacy: .public); relying on NSEvent flagsChanged monitor")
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
