import AppKit
@preconcurrency import ApplicationServices
@preconcurrency import Carbon.HIToolbox
import Foundation
import RustCoreBridge
import os

/// User-selectable macOS global dictation trigger shortcut persisted in `UserDefaults`.
public enum MacTriggerShortcut: Codable, Equatable, Hashable, Sendable {
    public static let userDefaultsKey = "com.voxflow.macos.triggerShortcut"
    public static let envOverrideKey = "VOXFLOW_TRIGGER_KEY"

    /// Intentional modifier mask excluding `.function`, `.numericPad`, and `.capsLock` because macOS HID sets `.function` automatically on F1-F20 and arrow keys.
    public static let relevantModifierMask: NSEvent.ModifierFlags = [.command, .option, .control, .shift]

    public static let presets: [MacTriggerShortcut] = [
        .f5,
        .fnHold,
        .rightOption,
        .rightCommand,
        .optionSpace
    ]

    case fnHold
    case f5
    case rightOption
    case rightCommand
    case optionSpace
    case customKey(keyCode: UInt16, modifiersRaw: UInt, label: String)

    /// Full title displayed in the Menu Bar shortcut submenu.
    public var menuTitle: String {
        switch self {
        case .f5:
            return "F5 (Function Key)"
        case .fnHold:
            return "Fn (Hold to Speak)"
        case .rightOption:
            return "Right Option (⌥)"
        case .rightCommand:
            return "Right Command (⌘)"
        case .optionSpace:
            return "Option + Space (⌥Space)"
        case .customKey(_, _, let label):
            return label
        }
    }

    /// Compact badge label for menu headers, picker pills, and dynamic onboarding instructions.
    public var shortLabel: String {
        switch self {
        case .f5:
            return "F5"
        case .fnHold:
            return "Fn (Hold)"
        case .rightOption:
            return "Right ⌥"
        case .rightCommand:
            return "Right ⌘"
        case .optionSpace:
            return "⌥Space"
        case .customKey(_, _, let label):
            return label
        }
    }

    /// Top Menu Bar command title reflecting whether double-tap hands-free is active on the current key.
    public var menuStartHandsFreeTitle: String {
        switch self {
        case .fnHold:
            return "Start Hands-Free Dictation"
        case .f5, .rightOption, .rightCommand, .optionSpace, .customKey:
            return "Start Hands-Free Dictation (\(shortLabel) × 2)"
        }
    }

    /// Primary instruction paragraph shown on `ZeroConfigWelcomeCardView`.
    public var welcomeBodyCopy: String {
        switch self {
        case .fnHold:
            return "Hold Fn for 0.25s to speak. Quick Fn taps stay free for macOS input-source switching. Audio stays on your Mac."
        case .f5, .rightOption, .rightCommand, .optionSpace, .customKey:
            return "Hold \(shortLabel) to speak, tap \(shortLabel) to latch hands-on, or double-tap \(shortLabel) for continuous paragraphs. Audio stays on your Mac."
        }
    }

    /// Sandbox prompt caption shown above the live test text field.
    public var welcomeTryPromptCopy: String {
        let keyName = (self == .fnHold) ? "Fn" : shortLabel
        return "Try right here. Hold \(keyName) and say \"Send it tomorrow at 3, wait no, 4 pm\"."
    }

    /// Placeholder shown inside the live test text field.
    public var welcomePlaceholderCopy: String {
        let keyName = (self == .fnHold) ? "Fn" : shortLabel
        return "Hold \(keyName) and speak…"
    }

    /// Accessibility button title shown when `AXIsProcessTrusted()` is false.
    public var enableAccessibilityButtonTitle: String {
        "Enable Auto-Paste (Accessibility)"
    }

    /// True when the shortcut uses `.keyDown`/`.keyUp` events that should be swallowed in focused apps.
    public var usesNonModifierKeyEvents: Bool {
        switch self {
        case .fnHold, .rightOption, .rightCommand:
            return false
        case .f5, .optionSpace, .customKey:
            return true
        }
    }

    /// Required primary modifiers (`.command`, `.option`, `.control`, `.shift`) for modifier+key shortcuts.
    public var requiredNonFunctionModifiers: NSEvent.ModifierFlags {
        switch self {
        case .fnHold, .f5, .rightOption, .rightCommand:
            return []
        case .optionSpace:
            return [.option]
        case .customKey(_, let rawMods, _):
            return NSEvent.ModifierFlags(rawValue: rawMods).intersection(Self.relevantModifierMask)
        }
    }

    /// Carbon `(keyCode, modifiers)` descriptor for `RegisterEventHotKey`, or `nil` for modifier-only triggers.
    public var carbonHotKeyDescriptor: (keyCode: UInt32, modifiers: UInt32)? {
        switch self {
        case .fnHold, .rightOption, .rightCommand:
            return nil
        case .f5:
            return (UInt32(kVK_F5), 0)
        case .optionSpace:
            return (UInt32(kVK_Space), UInt32(optionKey))
        case .customKey(let keyCode, let rawMods, _):
            let flags = NSEvent.ModifierFlags(rawValue: rawMods).intersection(Self.relevantModifierMask)
            var carbonMods: UInt32 = 0
            if flags.contains(.command) { carbonMods |= UInt32(cmdKey) }
            if flags.contains(.option) { carbonMods |= UInt32(optionKey) }
            if flags.contains(.control) { carbonMods |= UInt32(controlKey) }
            if flags.contains(.shift) { carbonMods |= UInt32(shiftKey) }
            return (UInt32(keyCode), carbonMods)
        }
    }

    /// Parses `VOXFLOW_TRIGGER_KEY` environment override values (`f5`, `fn_hold`, `right_option`, `right_command`, `option_space`).
    public static func parseEnvironmentOverride(_ raw: String) -> MacTriggerShortcut? {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "f5":
            return .f5
        case "fn_hold", "fn":
            return .fnHold
        case "right_option", "ralt", "ropt":
            return .rightOption
        case "right_command", "rcmd":
            return .rightCommand
        case "option_space", "alt_space", "opt_space":
            return .optionSpace
        default:
            return nil
        }
    }

    /// Loads the active trigger shortcut from `VOXFLOW_TRIGGER_KEY` or `UserDefaults`, defaulting to `.fnHold`.
    public static func load(
        from defaults: UserDefaults = .standard,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> MacTriggerShortcut {
        if let rawEnv = environment[Self.envOverrideKey],
           let parsed = parseEnvironmentOverride(rawEnv)
        {
            return parsed
        }
        if let data = defaults.data(forKey: Self.userDefaultsKey),
           let decoded = try? JSONDecoder().decode(MacTriggerShortcut.self, from: data)
        {
            return decoded
        }
        return .fnHold
    }

    /// Persists the trigger shortcut to `UserDefaults`.
    public func save(to defaults: UserDefaults = .standard) {
        guard let encoded = try? JSONEncoder().encode(self) else { return }
        defaults.set(encoded, forKey: Self.userDefaultsKey)
    }

    /// Captures a custom shortcut from a physical key-down event (`F1`-`F20` or modifier+key).
    public static func recorded(
        keyCode: UInt16,
        modifierFlags: NSEvent.ModifierFlags
    ) -> MacTriggerShortcut? {
        let cleanMods = modifierFlags.intersection(Self.relevantModifierMask)
        let code = Int(keyCode)

        if isModifierKeyCode(code) {
            return nil
        }
        if code == kVK_Escape && cleanMods.isEmpty {
            return nil
        }
        if code == kVK_F5 && cleanMods.isEmpty {
            return .f5
        }
        if code == kVK_Space && cleanMods == .option {
            return .optionSpace
        }

        let isFnKey = functionKeyLabel(forKeyCode: code) != nil
        let hasPrimaryModifier = !cleanMods.intersection([.command, .option, .control]).isEmpty
        guard isFnKey || hasPrimaryModifier else {
            return nil
        }
        guard let baseKeyName = keyDisplayName(forKeyCode: code) else {
            return nil
        }
        let fullLabel = formatShortcutLabel(modifiers: cleanMods, keyName: baseKeyName)
        return .customKey(
            keyCode: keyCode,
            modifiersRaw: cleanMods.rawValue,
            label: fullLabel
        )
    }

    /// True when `(keyCode, modifiers)` matches this shortcut's `.keyDown` trigger combination.
    public func matchesKeyDown(keyCode: UInt16, modifiers: NSEvent.ModifierFlags) -> Bool {
        let cleanMods = modifiers.intersection(Self.relevantModifierMask)
        switch self {
        case .fnHold, .rightOption, .rightCommand:
            return false
        case .f5:
            return Int(keyCode) == kVK_F5 && cleanMods.isEmpty
        case .optionSpace:
            return Int(keyCode) == kVK_Space && cleanMods == .option
        case .customKey(let targetCode, let rawMods, _):
            let targetMods = NSEvent.ModifierFlags(rawValue: rawMods).intersection(Self.relevantModifierMask)
            return keyCode == targetCode && cleanMods == targetMods
        }
    }

    /// Non-modifier target virtual key code when `usesNonModifierKeyEvents` is true.
    public var targetNonModifierKeyCode: UInt16? {
        switch self {
        case .fnHold, .rightOption, .rightCommand:
            return nil
        case .f5:
            return UInt16(kVK_F5)
        case .optionSpace:
            return UInt16(kVK_Space)
        case .customKey(let targetCode, _, _):
            return targetCode
        }
    }

    private static func isModifierKeyCode(_ code: Int) -> Bool {
        switch code {
        case kVK_Command, kVK_RightCommand,
             kVK_Shift, kVK_RightShift,
             kVK_Option, kVK_RightOption,
             kVK_Control, kVK_RightControl,
             kVK_CapsLock, kVK_Function, 179:
            return true
        default:
            return false
        }
    }

    private static func formatShortcutLabel(modifiers: NSEvent.ModifierFlags, keyName: String) -> String {
        var prefix = ""
        if modifiers.contains(.control) { prefix += "⌃" }
        if modifiers.contains(.option) { prefix += "⌥" }
        if modifiers.contains(.shift) { prefix += "⇧" }
        if modifiers.contains(.command) { prefix += "⌘" }
        return prefix + keyName
    }

    private static func functionKeyLabel(forKeyCode code: Int) -> String? {
        switch code {
        case kVK_F1: return "F1"
        case kVK_F2: return "F2"
        case kVK_F3: return "F3"
        case kVK_F4: return "F4"
        case kVK_F5: return "F5"
        case kVK_F6: return "F6"
        case kVK_F7: return "F7"
        case kVK_F8: return "F8"
        case kVK_F9: return "F9"
        case kVK_F10: return "F10"
        case kVK_F11: return "F11"
        case kVK_F12: return "F12"
        case kVK_F13: return "F13"
        case kVK_F14: return "F14"
        case kVK_F15: return "F15"
        case kVK_F16: return "F16"
        case kVK_F17: return "F17"
        case kVK_F18: return "F18"
        case kVK_F19: return "F19"
        case kVK_F20: return "F20"
        default: return nil
        }
    }

    private static func keyDisplayName(forKeyCode code: Int) -> String? {
        if let fnName = functionKeyLabel(forKeyCode: code) {
            return fnName
        }
        switch code {
        case kVK_Space: return "Space"
        case kVK_ANSI_A: return "A"
        case kVK_ANSI_B: return "B"
        case kVK_ANSI_C: return "C"
        case kVK_ANSI_D: return "D"
        case kVK_ANSI_E: return "E"
        case kVK_ANSI_F: return "F"
        case kVK_ANSI_G: return "G"
        case kVK_ANSI_H: return "H"
        case kVK_ANSI_I: return "I"
        case kVK_ANSI_J: return "J"
        case kVK_ANSI_K: return "K"
        case kVK_ANSI_L: return "L"
        case kVK_ANSI_M: return "M"
        case kVK_ANSI_N: return "N"
        case kVK_ANSI_O: return "O"
        case kVK_ANSI_P: return "P"
        case kVK_ANSI_Q: return "Q"
        case kVK_ANSI_R: return "R"
        case kVK_ANSI_S: return "S"
        case kVK_ANSI_T: return "T"
        case kVK_ANSI_U: return "U"
        case kVK_ANSI_V: return "V"
        case kVK_ANSI_W: return "W"
        case kVK_ANSI_X: return "X"
        case kVK_ANSI_Y: return "Y"
        case kVK_ANSI_Z: return "Z"
        case kVK_ANSI_0: return "0"
        case kVK_ANSI_1: return "1"
        case kVK_ANSI_2: return "2"
        case kVK_ANSI_3: return "3"
        case kVK_ANSI_4: return "4"
        case kVK_ANSI_5: return "5"
        case kVK_ANSI_6: return "6"
        case kVK_ANSI_7: return "7"
        case kVK_ANSI_8: return "8"
        case kVK_ANSI_9: return "9"
        case kVK_ANSI_Grave: return "`"
        case kVK_ANSI_Minus: return "-"
        case kVK_ANSI_Equal: return "="
        case kVK_ANSI_LeftBracket: return "["
        case kVK_ANSI_RightBracket: return "]"
        case kVK_ANSI_Backslash: return "\\"
        case kVK_ANSI_Semicolon: return ";"
        case kVK_ANSI_Quote: return "'"
        case kVK_ANSI_Comma: return ","
        case kVK_ANSI_Period: return "."
        case kVK_ANSI_Slash: return "/"
        case kVK_Tab: return "Tab"
        case kVK_Delete: return "⌫"
        case kVK_ForwardDelete: return "⌦"
        case kVK_LeftArrow: return "←"
        case kVK_RightArrow: return "→"
        case kVK_UpArrow: return "↑"
        case kVK_DownArrow: return "↓"
        default:
            return nil
        }
    }
}

private final class EventTapTargetBox: @unchecked Sendable {
    weak var trigger: GlobalFnTrigger?

    init(trigger: GlobalFnTrigger) {
        self.trigger = trigger
    }
}

private final class TriggerCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var monitors: [Any] = []
    private var tapPort: CFMachPort?
    private var tapRunLoopSource: CFRunLoopSource?
    private var tapTargetBox: EventTapTargetBox?
    private var carbonHandlerRef: EventHandlerRef?
    private var carbonTriggerHotKeyRef: EventHotKeyRef?
    private var carbonEscapeHotKeyRef: EventHotKeyRef?
    private var carbonTargetBox: EventTapTargetBox?
    private var fnHoldWorkItem: DispatchWorkItem?
    private var trustPollTimer: DispatchSourceTimer?

    var hasActiveEventTap: Bool {
        lock.lock()
        defer { lock.unlock() }
        return tapPort != nil
    }

    var hasActiveCarbonHandler: Bool {
        lock.lock()
        defer { lock.unlock() }
        return carbonHandlerRef != nil
    }

    var hasActiveCarbonTriggerHotKey: Bool {
        lock.lock()
        defer { lock.unlock() }
        return carbonTriggerHotKeyRef != nil
    }

    var hasActiveCarbonEscapeHotKey: Bool {
        lock.lock()
        defer { lock.unlock() }
        return carbonEscapeHotKeyRef != nil
    }

    func currentTapPort() -> CFMachPort? {
        lock.lock()
        defer { lock.unlock() }
        return tapPort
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

    func setEventTap(
        port: CFMachPort?,
        source: CFRunLoopSource?,
        targetBox: EventTapTargetBox?
    ) {
        lock.lock()
        let oldPort = tapPort
        let oldSource = tapRunLoopSource
        tapPort = port
        tapRunLoopSource = source
        tapTargetBox = targetBox
        lock.unlock()

        if let oldSource {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), oldSource, .commonModes)
        }
        if let oldPort {
            CGEvent.tapEnable(tap: oldPort, enable: false)
            CFMachPortInvalidate(oldPort)
        }
    }

    func setCarbonEventHandler(
        handler: EventHandlerRef?,
        targetBox: EventTapTargetBox?
    ) {
        lock.lock()
        let oldHandler = carbonHandlerRef
        carbonHandlerRef = handler
        if let oldHandler {
            _ = RemoveEventHandler(oldHandler)
        }
        carbonTargetBox = targetBox
        lock.unlock()
    }

    func setCarbonTriggerHotKey(_ hotKey: EventHotKeyRef?) {
        lock.lock()
        let oldHotKey = carbonTriggerHotKeyRef
        carbonTriggerHotKeyRef = hotKey
        lock.unlock()
        if let oldHotKey {
            _ = UnregisterEventHotKey(oldHotKey)
        }
    }

    func setCarbonEscapeHotKey(_ hotKey: EventHotKeyRef?) {
        lock.lock()
        let oldHotKey = carbonEscapeHotKeyRef
        carbonEscapeHotKeyRef = hotKey
        lock.unlock()
        if let oldHotKey {
            _ = UnregisterEventHotKey(oldHotKey)
        }
    }

    func setFnHoldWorkItem(_ item: DispatchWorkItem?) {
        lock.lock()
        let old = fnHoldWorkItem
        fnHoldWorkItem = item
        lock.unlock()
        old?.cancel()
    }

    func setTrustPollTimer(_ timer: DispatchSourceTimer?) {
        lock.lock()
        let old = trustPollTimer
        trustPollTimer = timer
        lock.unlock()
        old?.cancel()
    }

    func stopAll() {
        setFnHoldWorkItem(nil)
        setTrustPollTimer(nil)
        setCarbonEscapeHotKey(nil)
        setCarbonTriggerHotKey(nil)
        setCarbonEventHandler(handler: nil, targetBox: nil)
        setEventTap(port: nil, source: nil, targetBox: nil)
        setMonitors([])
    }
}

private enum TriggerPressPhase: Equatable {
    case idle
    case pendingFnHold(downAt: MonotonicMillis, generation: UInt64)
    case fnChordSuppressed
    case activeHold(downAt: MonotonicMillis, sourceKeyCode: UInt16, wasDoubleTap: Bool)
}

/// Global and local macOS trigger monitor using Carbon `RegisterEventHotKey` (zero Accessibility TCC requirement) for `.f5`, `.optionSpace`, and `.customKey`, plus `.flagsChanged` monitoring for `250 ms` conflict-free `.fnHold` and right modifiers.
@MainActor
public final class GlobalFnTrigger {
    nonisolated public static let doubleTapWindowMillis: UInt64 = 300
    nonisolated public static let fnHoldThresholdMillis: UInt64 = 250
    nonisolated public static let pttHysteresisMillis: UInt64 = 220
    nonisolated public static let carbonHotKeySignature: OSType = 0x5658_464C
    nonisolated public static let carbonTriggerHotKeyID: UInt32 = 1
    nonisolated public static let carbonEscapeHotKeyID: UInt32 = 2

    private static let syntheticDirectSourceKeyCode: UInt16 = UInt16.max
    private static let carbonHotKeySourceKeyCode: UInt16 = UInt16.max - 1

    private let cleanup = TriggerCleanupBox()
    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "GlobalTrigger")

    public private(set) var lastCarbonHandlerInstallStatus: OSStatus = noErr
    public private(set) var lastCarbonTriggerHotKeyStatus: OSStatus = noErr

    public var shortcut: MacTriggerShortcut {
        didSet {
            guard shortcut != oldValue else { return }
            resetTransientPressState()
            if isStarted {
                refreshMonitoringBackend()
            }
        }
    }

    public var isRecordingCustomShortcut: Bool = false {
        didSet {
            guard isRecordingCustomShortcut != oldValue else { return }
            resetTransientPressState()
            pendingRecordedModifierKeyCode = nil
            if isStarted {
                refreshMonitoringBackend()
            }
        }
    }

    /// Registers temporary global `Esc` (`kVK_Escape`) via Carbon `RegisterEventHotKey` only while an active dictation session is open so `Stop Dictation (Esc)` works without Accessibility trust.
    public var isSessionCancelHotKeyArmed: Bool = false {
        didSet {
            guard isSessionCancelHotKeyArmed != oldValue else { return }
            updateCarbonEscapeHotKeyRegistration()
        }
    }

    private var isStarted: Bool = false
    private var phase: TriggerPressPhase = .idle
    private var holdGeneration: UInt64 = 0
    private var lastTapReleaseMillis: MonotonicMillis = MonotonicMillis(0)
    private var pendingRecordedModifierKeyCode: Int?
    private var pendingReleasedKeyCodeToSwallow: UInt16?

    private var lastDeduplicatedType: NSEvent.EventType?
    private var lastDeduplicatedKeyCode: UInt16 = 0
    private var lastDeduplicatedTimestamp: TimeInterval = -1.0
    private var lastDeduplicatedConsumed: Bool = false

    public var onTriggerDown: (@MainActor (_ now: MonotonicMillis) -> Void)?
    public var onTriggerUp: (@MainActor (_ now: MonotonicMillis) -> Void)?
    public var onDoubleTap: (@MainActor (_ now: MonotonicMillis) -> Void)?
    public var onEscapePressed: (@MainActor (_ now: MonotonicMillis) -> Bool)?
    public var onEnterPressed: (@MainActor (_ now: MonotonicMillis) -> Bool)?
    public var onUndoShortcutPressed: (@MainActor (_ now: MonotonicMillis) -> Bool)?
    public var onCustomShortcutRecorded: (@MainActor (_ recorded: MacTriggerShortcut?) -> Void)?

    public init(shortcut: MacTriggerShortcut = .load()) {
        self.shortcut = shortcut
    }

    deinit {
        cleanup.stopAll()
    }

    /// True when a `CGEventTap` is currently attached to `CFRunLoopGetMain()` for swallowing non-modifier trigger keys.
    public var isCGEventTapActive: Bool {
        cleanup.hasActiveEventTap
    }

    /// True when Carbon `RegisterEventHotKey` is actively registered for the current non-modifier trigger shortcut.
    public var isCarbonHotKeyActive: Bool {
        cleanup.hasActiveCarbonTriggerHotKey
    }

    /// Diagnostic summary of global trigger shortcut registration health.
    public var triggerRegistrationHealthSummary: String {
        if shortcut.carbonHotKeyDescriptor == nil {
            return isCGEventTapActive ? "active (cg_event_tap)" : "active (modifier_monitor)"
        }
        if isCarbonHotKeyActive {
            return "active (carbon_hotkey status=0)"
        }
        if lastCarbonTriggerHotKeyStatus == OSStatus(eventHotKeyExistsErr) {
            return isCGEventTapActive
                ? "conflict_fallback (eventHotKeyExistsErr=-9878 cg_event_tap)"
                : "conflict (eventHotKeyExistsErr=-9878)"
        }
        if isCGEventTapActive {
            return "active (cg_event_tap status=\(lastCarbonTriggerHotKeyStatus))"
        }
        return "inactive (status=\(lastCarbonTriggerHotKeyStatus))"
    }

    /// Non-destructively probes Carbon `RegisterEventHotKey` health for `--doctor` and releases the probe immediately.
    nonisolated public static func probeHotKeyHealthForDoctor(
        shortcut: MacTriggerShortcut,
        hasRunningAgentInstance: Bool
    ) -> String {
        guard let descriptor = shortcut.carbonHotKeyDescriptor else {
            return "modifier_monitor_ready"
        }
        guard let target = GetApplicationEventTarget() ?? GetEventDispatcherTarget() else {
            return hasRunningAgentInstance ? "agent_running" : "no_event_target"
        }
        var probeRef: EventHotKeyRef?
        let probeID = EventHotKeyID(signature: carbonHotKeySignature, id: 99)
        let status = RegisterEventHotKey(
            descriptor.keyCode,
            descriptor.modifiers,
            probeID,
            target,
            0,
            &probeRef
        )
        if let probeRef {
            _ = UnregisterEventHotKey(probeRef)
        }
        if status == noErr {
            return "carbon_hotkey_ready"
        }
        if status == OSStatus(eventHotKeyExistsErr) {
            return hasRunningAgentInstance
                ? "carbon_hotkey_active_in_running_agent"
                : "conflict_eventHotKeyExistsErr_-9878"
        }
        return "status_\(status)"
    }

    public func start() {
        isStarted = true
        refreshMonitoringBackend()
    }

    public func stop() {
        isStarted = false
        cleanup.stopAll()
        lastCarbonTriggerHotKeyStatus = noErr
        resetTransientPressState()
    }

    /// Processes a direct `0 ms` physical trigger press/release edge idempotently.
    public func handlePhysicalTriggerEdge(pressed: Bool, at now: MonotonicMillis = .now()) {
        if pressed {
            pendingReleasedKeyCodeToSwallow = nil
            fireInstantPress(sourceKeyCode: Self.syntheticDirectSourceKeyCode, at: now)
        } else {
            fireInstantRelease(matchingSourceKeyCode: nil, at: now)
        }
    }

    /// Processes a Carbon `kEventHotKeyPressed` or `kEventHotKeyReleased` notification (`id = 1` trigger shortcut, `id = 2` active-session Escape).
    public func handleCarbonHotKeyEvent(
        hotKeyID: UInt32 = GlobalFnTrigger.carbonTriggerHotKeyID,
        pressed: Bool,
        at now: MonotonicMillis = .now()
    ) {
        if hotKeyID == Self.carbonEscapeHotKeyID {
            if pressed {
                _ = onEscapePressed?(now)
            }
            return
        }
        guard hotKeyID == Self.carbonTriggerHotKeyID, !isRecordingCustomShortcut else {
            return
        }
        if pressed {
            if case .pendingFnHold = phase {
                cleanup.setFnHoldWorkItem(nil)
                phase = .idle
            }
            pendingReleasedKeyCodeToSwallow = nil
            fireInstantPress(sourceKeyCode: Self.carbonHotKeySourceKeyCode, at: now)
        } else {
            fireInstantRelease(matchingSourceKeyCode: nil, at: now)
        }
    }

    /// Advances a pending `250 ms` `.fnHold` timer deterministically when `now >= downAt + 250 ms`.
    @discardableResult
    public func advancePendingHoldTimerIfDue(at now: MonotonicMillis) -> Bool {
        guard case let .pendingFnHold(downAt, gen) = phase else {
            return false
        }
        guard now.rawValue >= downAt.rawValue,
              (now.rawValue - downAt.rawValue) >= Self.fnHoldThresholdMillis
        else {
            return false
        }
        activatePendingFnHold(expectedGeneration: gen)
        return true
    }

    /// Processes a `.flagsChanged` modifier event for `.fnHold`, `.rightOption`, `.rightCommand`, modifier-before-key release, and chord cancellation.
    public func handleFlagsChanged(
        keyCode: UInt16,
        modifiers: NSEvent.ModifierFlags,
        rawDeviceFlags: UInt = 0,
        at now: MonotonicMillis = .now()
    ) {
        let code = Int(keyCode)

        if isRecordingCustomShortcut {
            handleRecordingModifierFlags(code: code, modifiers: modifiers, rawDeviceFlags: rawDeviceFlags)
            return
        }

        if case .pendingFnHold = phase, code != kVK_Function && code != 179 {
            cleanup.setFnHoldWorkItem(nil)
            phase = .fnChordSuppressed
            return
        }

        switch shortcut {
        case .fnHold:
            guard code == kVK_Function || code == 179 else { return }
            let fnPressed = modifiers.contains(.function)
            handleFnHoldModifierEdge(pressed: fnPressed, at: now)

        case .rightOption:
            guard code == kVK_RightOption else { return }
            let rightOptPressed = Self.isRightOptionActive(modifiers: modifiers, rawDeviceFlags: rawDeviceFlags)
            if rightOptPressed {
                fireInstantPress(sourceKeyCode: keyCode, at: now)
            } else {
                fireInstantRelease(matchingSourceKeyCode: keyCode, at: now)
            }

        case .rightCommand:
            guard code == kVK_RightCommand else { return }
            let rightCmdPressed = Self.isRightCommandActive(modifiers: modifiers, rawDeviceFlags: rawDeviceFlags)
            if rightCmdPressed {
                fireInstantPress(sourceKeyCode: keyCode, at: now)
            } else {
                fireInstantRelease(matchingSourceKeyCode: keyCode, at: now)
            }

        case .f5:
            break

        case .optionSpace, .customKey:
            let requiredMods = shortcut.requiredNonFunctionModifiers
            if !requiredMods.isEmpty,
               case let .activeHold(_, activeCode, _) = phase
            {
                let cleanMods = modifiers.intersection(MacTriggerShortcut.relevantModifierMask)
                if !cleanMods.isSuperset(of: requiredMods) {
                    if activeCode != Self.syntheticDirectSourceKeyCode
                        && activeCode != Self.carbonHotKeySourceKeyCode
                    {
                        pendingReleasedKeyCodeToSwallow = activeCode
                    }
                    fireInstantRelease(matchingSourceKeyCode: nil, at: now)
                }
            }
        }
    }

    /// Processes a `.keyDown` or `.keyUp` event and returns `true` when consumed (swallowed).
    @discardableResult
    public func handleKeyEvent(
        isKeyDown: Bool,
        keyCode: UInt16,
        modifiers: NSEvent.ModifierFlags = [],
        isRepeat: Bool = false,
        at now: MonotonicMillis = .now()
    ) -> Bool {
        if isRecordingCustomShortcut {
            pendingRecordedModifierKeyCode = nil
            guard isKeyDown else { return true }
            if Int(keyCode) == kVK_Escape && modifiers.intersection(MacTriggerShortcut.relevantModifierMask).isEmpty {
                isRecordingCustomShortcut = false
                onCustomShortcutRecorded?(nil)
                return true
            }
            if let captured = MacTriggerShortcut.recorded(keyCode: keyCode, modifierFlags: modifiers) {
                isRecordingCustomShortcut = false
                onCustomShortcutRecorded?(captured)
                return true
            }
            return true
        }

        if isKeyDown, case .pendingFnHold = phase {
            cleanup.setFnHoldWorkItem(nil)
            phase = .fnChordSuppressed
        }

        if isKeyDown {
            if shortcut.matchesKeyDown(keyCode: keyCode, modifiers: modifiers) {
                pendingReleasedKeyCodeToSwallow = nil
                if !isRepeat {
                    fireInstantPress(sourceKeyCode: keyCode, at: now)
                }
                return true
            }
            if case let .activeHold(_, activeCode, _) = phase, activeCode == keyCode {
                return true
            }
            return processSpecialSessionKeyDown(keyCode: Int(keyCode), modifiers: modifiers, at: now)
        } else {
            if pendingReleasedKeyCodeToSwallow == keyCode {
                pendingReleasedKeyCodeToSwallow = nil
                return true
            }
            if case let .activeHold(_, activeCode, _) = phase, activeCode == keyCode {
                fireInstantRelease(matchingSourceKeyCode: keyCode, at: now)
                return true
            }
            if let targetCode = shortcut.targetNonModifierKeyCode,
               targetCode == keyCode,
               shortcut.matchesKeyDown(keyCode: keyCode, modifiers: modifiers)
            {
                return true
            }
            return false
        }
    }

    /// Entry point shared by `NSEvent` global/local monitors and `VoxFlowIMKController` with HID timestamp deduplication.
    @discardableResult
    public func processNSEvent(_ event: NSEvent) -> Bool {
        let evType = event.type
        let isRepeat = (evType == .keyDown) ? event.isARepeat : false
        return processExtractedEvent(
            type: evType,
            keyCode: event.keyCode,
            modifierFlags: event.modifierFlags,
            timestamp: event.timestamp,
            isRepeat: isRepeat
        )
    }

    /// Processes Sendable value fields extracted from an `NSEvent` without sending non-Sendable `NSEvent` across isolation boundaries.
    @discardableResult
    public func processExtractedEvent(
        type evType: NSEvent.EventType,
        keyCode: UInt16,
        modifierFlags: NSEvent.ModifierFlags,
        timestamp ts: TimeInterval,
        isRepeat: Bool
    ) -> Bool {
        if ts > 0,
           lastDeduplicatedType == evType,
           lastDeduplicatedKeyCode == keyCode,
           abs(ts - lastDeduplicatedTimestamp) < 0.000_5
        {
            return lastDeduplicatedConsumed
        }

        let carbonOwnsTriggerKey = cleanup.hasActiveCarbonTriggerHotKey && !isRecordingCustomShortcut
        let consumed: Bool
        switch evType {
        case .flagsChanged:
            handleFlagsChanged(
                keyCode: keyCode,
                modifiers: modifierFlags,
                rawDeviceFlags: modifierFlags.rawValue,
                at: .now()
            )
            consumed = false
        case .keyDown:
            if carbonOwnsTriggerKey {
                if Int(keyCode) == kVK_Escape && cleanup.hasActiveCarbonEscapeHotKey {
                    consumed = false
                } else {
                    consumed = processSpecialSessionKeyDown(
                        keyCode: Int(keyCode),
                        modifiers: modifierFlags,
                        at: .now()
                    )
                }
            } else {
                consumed = handleKeyEvent(
                    isKeyDown: true,
                    keyCode: keyCode,
                    modifiers: modifierFlags,
                    isRepeat: isRepeat,
                    at: .now()
                )
            }
        case .keyUp:
            if carbonOwnsTriggerKey {
                consumed = false
            } else {
                consumed = handleKeyEvent(
                    isKeyDown: false,
                    keyCode: keyCode,
                    modifiers: modifierFlags,
                    isRepeat: false,
                    at: .now()
                )
            }
        default:
            consumed = false
        }

        if ts > 0 {
            lastDeduplicatedType = evType
            lastDeduplicatedKeyCode = keyCode
            lastDeduplicatedTimestamp = ts
            lastDeduplicatedConsumed = consumed
        }
        return consumed
    }

    public func processSpecialKeyEvent(_ event: NSEvent) -> Bool {
        processNSEvent(event)
    }

    private func processSpecialSessionKeyDown(
        keyCode: Int,
        modifiers: NSEvent.ModifierFlags,
        at now: MonotonicMillis
    ) -> Bool {
        let cleanMods = modifiers.intersection(MacTriggerShortcut.relevantModifierMask)
        if keyCode == kVK_Escape {
            return onEscapePressed?(now) ?? false
        }
        if keyCode == kVK_Return || keyCode == kVK_ANSI_KeypadEnter {
            return onEnterPressed?(now) ?? false
        }
        if keyCode == kVK_ANSI_Z && cleanMods == .command {
            return onUndoShortcutPressed?(now) ?? false
        }
        return false
    }

    private func handleRecordingModifierFlags(
        code: Int,
        modifiers: NSEvent.ModifierFlags,
        rawDeviceFlags: UInt
    ) {
        if code == kVK_RightOption {
            let down = Self.isRightOptionActive(modifiers: modifiers, rawDeviceFlags: rawDeviceFlags)
            if down {
                pendingRecordedModifierKeyCode = kVK_RightOption
            } else if pendingRecordedModifierKeyCode == kVK_RightOption {
                pendingRecordedModifierKeyCode = nil
                isRecordingCustomShortcut = false
                onCustomShortcutRecorded?(.rightOption)
            }
        } else if code == kVK_RightCommand {
            let down = Self.isRightCommandActive(modifiers: modifiers, rawDeviceFlags: rawDeviceFlags)
            if down {
                pendingRecordedModifierKeyCode = kVK_RightCommand
            } else if pendingRecordedModifierKeyCode == kVK_RightCommand {
                pendingRecordedModifierKeyCode = nil
                isRecordingCustomShortcut = false
                onCustomShortcutRecorded?(.rightCommand)
            }
        } else {
            pendingRecordedModifierKeyCode = nil
        }
    }

    private func handleFnHoldModifierEdge(pressed: Bool, at now: MonotonicMillis) {
        if pressed {
            guard phase == .idle else { return }
            holdGeneration &+= 1
            let gen = holdGeneration
            phase = .pendingFnHold(downAt: now, generation: gen)

            let workItem = DispatchWorkItem { [weak self] in
                MainActor.assumeIsolated {
                    self?.activatePendingFnHold(expectedGeneration: gen)
                }
            }
            cleanup.setFnHoldWorkItem(workItem)
            DispatchQueue.main.asyncAfter(
                deadline: .now() + .milliseconds(Int(Self.fnHoldThresholdMillis)),
                execute: workItem
            )
        } else {
            cleanup.setFnHoldWorkItem(nil)
            switch phase {
            case .idle:
                break
            case .fnChordSuppressed:
                phase = .idle
            case .pendingFnHold(let downAt, _):
                phase = .idle
                lastTapReleaseMillis = MonotonicMillis(0)
                if now.rawValue >= downAt.rawValue && (now.rawValue - downAt.rawValue) >= Self.fnHoldThresholdMillis {
                    onTriggerDown?(downAt)
                    onTriggerUp?(now)
                }
            case .activeHold(_, let srcCode, _):
                guard Int(srcCode) == kVK_Function || srcCode == 179 else { return }
                phase = .idle
                lastTapReleaseMillis = MonotonicMillis(0)
                onTriggerUp?(now)
            }
        }
    }

    private func activatePendingFnHold(expectedGeneration: UInt64) {
        guard case let .pendingFnHold(downAt, gen) = phase,
              gen == expectedGeneration
        else {
            return
        }
        cleanup.setFnHoldWorkItem(nil)
        phase = .activeHold(
            downAt: downAt,
            sourceKeyCode: UInt16(kVK_Function),
            wasDoubleTap: false
        )
        lastTapReleaseMillis = MonotonicMillis(0)
        onTriggerDown?(downAt)
    }

    private func fireInstantPress(sourceKeyCode: UInt16, at now: MonotonicMillis) {
        if case .activeHold = phase {
            return
        }
        cleanup.setFnHoldWorkItem(nil)
        let sinceLastRelease = now.rawValue >= lastTapReleaseMillis.rawValue
            ? (now.rawValue - lastTapReleaseMillis.rawValue)
            : UInt64.max

        if lastTapReleaseMillis.rawValue > 0 && sinceLastRelease <= Self.doubleTapWindowMillis {
            lastTapReleaseMillis = MonotonicMillis(0)
            phase = .activeHold(downAt: now, sourceKeyCode: sourceKeyCode, wasDoubleTap: true)
            onDoubleTap?(now)
        } else {
            phase = .activeHold(downAt: now, sourceKeyCode: sourceKeyCode, wasDoubleTap: false)
            onTriggerDown?(now)
        }
    }

    private func fireInstantRelease(matchingSourceKeyCode: UInt16?, at now: MonotonicMillis) {
        guard case let .activeHold(downAt, activeCode, wasDoubleTap) = phase else {
            return
        }
        if let expected = matchingSourceKeyCode, expected != activeCode {
            return
        }
        phase = .idle
        let holdDuration = now.rawValue >= downAt.rawValue
            ? (now.rawValue - downAt.rawValue)
            : 0
        if !wasDoubleTap && holdDuration < Self.pttHysteresisMillis {
            lastTapReleaseMillis = now
        } else {
            lastTapReleaseMillis = MonotonicMillis(0)
        }
        onTriggerUp?(now)
    }

    private func resetTransientPressState() {
        cleanup.setFnHoldWorkItem(nil)
        phase = .idle
        lastTapReleaseMillis = MonotonicMillis(0)
        pendingReleasedKeyCodeToSwallow = nil
    }

    public func refreshMonitoringBackend() {
        guard isStarted else { return }

        ensureCarbonEventHandlerInstalled()
        updateCarbonTriggerHotKeyRegistration()
        updateCarbonEscapeHotKeyRegistration()

        let needsCGEventTap = isRecordingCustomShortcut
            || (shortcut.usesNonModifierKeyEvents && !cleanup.hasActiveCarbonTriggerHotKey)

        if needsCGEventTap && AXIsProcessTrusted() {
            if installCGEventTap() {
                cleanup.setMonitors([])
                cleanup.setTrustPollTimer(nil)
                return
            }
        }

        cleanup.setEventTap(port: nil, source: nil, targetBox: nil)
        installNSEventMonitors()

        if needsCGEventTap {
            startAccessibilityUpgradePollIfNeeded()
        } else {
            cleanup.setTrustPollTimer(nil)
        }
    }

    // Carbon RegisterEventHotKey operates via WindowServer without AXIsProcessTrusted(), surviving ad-hoc CDHash upgrades while swallowing trigger keys and delivering exact press/release edges.
    // HIToolbox requires GetApplicationEventTarget() for background LSUIElement menu-bar apps, falling back to GetEventDispatcherTarget() before NSApp initialization.
    private func ensureCarbonEventHandlerInstalled() {
        if cleanup.hasActiveCarbonHandler {
            return
        }
        guard let appTarget = GetApplicationEventTarget() ?? GetEventDispatcherTarget() else {
            return
        }
        let targetBox = EventTapTargetBox(trigger: self)
        var eventTypes: [EventTypeSpec] = [
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed)),
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyReleased))
        ]

        let callback: EventHandlerUPP = { _, event, userInfo in
            guard let event, let userInfo else {
                return OSStatus(eventNotHandledErr)
            }
            var hotKeyID = EventHotKeyID()
            let paramStatus = GetEventParameter(
                event,
                EventParamName(kEventParamDirectObject),
                EventParamType(typeEventHotKeyID),
                nil,
                MemoryLayout<EventHotKeyID>.size,
                nil,
                &hotKeyID
            )
            guard paramStatus == noErr,
                  hotKeyID.signature == GlobalFnTrigger.carbonHotKeySignature
            else {
                return OSStatus(eventNotHandledErr)
            }
            let kind = GetEventKind(event)
            let isPressed: Bool
            if kind == UInt32(kEventHotKeyPressed) {
                isPressed = true
            } else if kind == UInt32(kEventHotKeyReleased) {
                isPressed = false
            } else {
                return OSStatus(eventNotHandledErr)
            }
            let targetID = hotKeyID.id
            let box = Unmanaged<EventTapTargetBox>.fromOpaque(userInfo).takeUnretainedValue()
            if Thread.isMainThread {
                MainActor.assumeIsolated {
                    box.trigger?.handleCarbonHotKeyEvent(hotKeyID: targetID, pressed: isPressed, at: .now())
                }
            } else {
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        box.trigger?.handleCarbonHotKeyEvent(hotKeyID: targetID, pressed: isPressed, at: .now())
                    }
                }
            }
            return noErr
        }

        var handlerRef: EventHandlerRef?
        let installStatus = InstallEventHandler(
            appTarget,
            callback,
            eventTypes.count,
            &eventTypes,
            Unmanaged.passUnretained(targetBox).toOpaque(),
            &handlerRef
        )
        lastCarbonHandlerInstallStatus = installStatus
        if installStatus == noErr, let handlerRef {
            cleanup.setCarbonEventHandler(handler: handlerRef, targetBox: targetBox)
        } else {
            logger.error("Carbon InstallEventHandler failed with OSStatus \(installStatus, privacy: .public)")
        }
    }

    private func updateCarbonTriggerHotKeyRegistration() {
        cleanup.setCarbonTriggerHotKey(nil)
        guard isStarted, !isRecordingCustomShortcut else {
            lastCarbonTriggerHotKeyStatus = noErr
            return
        }
        guard let descriptor = shortcut.carbonHotKeyDescriptor else {
            lastCarbonTriggerHotKeyStatus = noErr
            return
        }
        guard let appTarget = GetApplicationEventTarget() ?? GetEventDispatcherTarget() else {
            lastCarbonTriggerHotKeyStatus = OSStatus(eventInternalErr)
            return
        }
        var hotKeyRef: EventHotKeyRef?
        let hotKeyID = EventHotKeyID(
            signature: Self.carbonHotKeySignature,
            id: Self.carbonTriggerHotKeyID
        )
        let status = RegisterEventHotKey(
            descriptor.keyCode,
            descriptor.modifiers,
            hotKeyID,
            appTarget,
            0,
            &hotKeyRef
        )
        lastCarbonTriggerHotKeyStatus = status
        if status == noErr, let hotKeyRef {
            cleanup.setCarbonTriggerHotKey(hotKeyRef)
        } else if status == OSStatus(eventHotKeyExistsErr) {
            logger.warning(
                "Carbon RegisterEventHotKey conflict (eventHotKeyExistsErr=-9878) for \(self.shortcut.shortLabel, privacy: .public); another application already holds this global shortcut"
            )
        } else {
            logger.error(
                "Carbon RegisterEventHotKey failed (OSStatus=\(status, privacy: .public)) for \(self.shortcut.shortLabel, privacy: .public)"
            )
        }
    }

    private func updateCarbonEscapeHotKeyRegistration() {
        guard isStarted,
              !isRecordingCustomShortcut,
              isSessionCancelHotKeyArmed,
              let appTarget = GetApplicationEventTarget() ?? GetEventDispatcherTarget()
        else {
            cleanup.setCarbonEscapeHotKey(nil)
            return
        }
        if cleanup.hasActiveCarbonEscapeHotKey {
            return
        }
        ensureCarbonEventHandlerInstalled()
        var escapeRef: EventHotKeyRef?
        let hotKeyID = EventHotKeyID(
            signature: Self.carbonHotKeySignature,
            id: Self.carbonEscapeHotKeyID
        )
        let status = RegisterEventHotKey(
            UInt32(kVK_Escape),
            0,
            hotKeyID,
            appTarget,
            0,
            &escapeRef
        )
        if status == noErr, let escapeRef {
            cleanup.setCarbonEscapeHotKey(escapeRef)
        }
    }

    private func startAccessibilityUpgradePollIfNeeded() {
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now() + 1.5, repeating: 1.5)
        timer.setEventHandler { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.isStarted else { return }
                if AXIsProcessTrusted() {
                    self.refreshMonitoringBackend()
                }
            }
        }
        timer.resume()
        cleanup.setTrustPollTimer(timer)
    }

    private func installCGEventTap() -> Bool {
        if cleanup.hasActiveEventTap {
            return true
        }
        let targetBox = EventTapTargetBox(trigger: self)
        let eventMask: CGEventMask =
            (1 << CGEventType.keyDown.rawValue)
            | (1 << CGEventType.keyUp.rawValue)
            | (1 << CGEventType.flagsChanged.rawValue)

        let callback: CGEventTapCallBack = { _, type, cgEvent, userInfo in
            guard let userInfo else {
                return Unmanaged.passUnretained(cgEvent)
            }
            let box = Unmanaged<EventTapTargetBox>.fromOpaque(userInfo).takeUnretainedValue()
            if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                MainActor.assumeIsolated {
                    box.trigger?.reenableEventTap()
                }
                return Unmanaged.passUnretained(cgEvent)
            }
            let keyCode = UInt16(truncatingIfNeeded: cgEvent.getIntegerValueField(.keyboardEventKeycode))
            let rawFlagsValue = cgEvent.flags.rawValue
            let isRepeat = (type == .keyDown) && (cgEvent.getIntegerValueField(.keyboardEventAutorepeat) != 0)
            let consumed = MainActor.assumeIsolated {
                box.trigger?.processExtractedCGEvent(
                    type: type,
                    keyCode: keyCode,
                    cgFlagsRaw: rawFlagsValue,
                    isRepeat: isRepeat
                ) ?? false
            }
            return consumed ? nil : Unmanaged.passUnretained(cgEvent)
        }

        guard let port = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: eventMask,
            callback: callback,
            userInfo: Unmanaged.passUnretained(targetBox).toOpaque()
        ),
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, port, 0)
        else {
            return false
        }

        CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
        CGEvent.tapEnable(tap: port, enable: true)
        cleanup.setEventTap(port: port, source: source, targetBox: targetBox)
        return true
    }

    private func reenableEventTap() {
        guard let port = cleanup.currentTapPort() else { return }
        CGEvent.tapEnable(tap: port, enable: true)
    }

    private func processExtractedCGEvent(
        type: CGEventType,
        keyCode: UInt16,
        cgFlagsRaw: UInt64,
        isRepeat: Bool
    ) -> Bool {
        let cgFlags = CGEventFlags(rawValue: cgFlagsRaw)
        let modifiers = Self.modifiersFromCGEventFlags(cgFlags)
        let rawFlags = UInt(truncatingIfNeeded: cgFlagsRaw)
        let now = MonotonicMillis.now()

        switch type {
        case .flagsChanged:
            handleFlagsChanged(
                keyCode: keyCode,
                modifiers: modifiers,
                rawDeviceFlags: rawFlags,
                at: now
            )
            return false
        case .keyDown:
            return handleKeyEvent(
                isKeyDown: true,
                keyCode: keyCode,
                modifiers: modifiers,
                isRepeat: isRepeat,
                at: now
            )
        case .keyUp:
            return handleKeyEvent(
                isKeyDown: false,
                keyCode: keyCode,
                modifiers: modifiers,
                isRepeat: false,
                at: now
            )
        default:
            return false
        }
    }

    private func installNSEventMonitors() {
        var installed: [Any] = []
        let eventMask: NSEvent.EventTypeMask = [.flagsChanged, .keyDown, .keyUp]

        if let globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: eventMask, handler: { [weak self] event in
            let evType = event.type
            let keyCode = event.keyCode
            let modFlags = event.modifierFlags
            let ts = event.timestamp
            let isRep = (evType == .keyDown) ? event.isARepeat : false
            MainActor.assumeIsolated {
                _ = self?.processExtractedEvent(
                    type: evType,
                    keyCode: keyCode,
                    modifierFlags: modFlags,
                    timestamp: ts,
                    isRepeat: isRep
                )
            }
        }) {
            installed.append(globalMonitor)
        }

        if let localMonitor = NSEvent.addLocalMonitorForEvents(matching: eventMask, handler: { [weak self] event in
            let evType = event.type
            let keyCode = event.keyCode
            let modFlags = event.modifierFlags
            let ts = event.timestamp
            let isRep = (evType == .keyDown) ? event.isARepeat : false
            let consumed = MainActor.assumeIsolated {
                self?.processExtractedEvent(
                    type: evType,
                    keyCode: keyCode,
                    modifierFlags: modFlags,
                    timestamp: ts,
                    isRepeat: isRep
                ) ?? false
            }
            return consumed ? nil : event
        }) {
            installed.append(localMonitor)
        }

        cleanup.setMonitors(installed)
    }

    private static func modifiersFromCGEventFlags(_ flags: CGEventFlags) -> NSEvent.ModifierFlags {
        var out: NSEvent.ModifierFlags = []
        if flags.contains(.maskCommand) { out.insert(.command) }
        if flags.contains(.maskAlternate) { out.insert(.option) }
        if flags.contains(.maskControl) { out.insert(.control) }
        if flags.contains(.maskShift) { out.insert(.shift) }
        if flags.contains(.maskSecondaryFn) { out.insert(.function) }
        if flags.contains(.maskAlphaShift) { out.insert(.capsLock) }
        if flags.contains(.maskNumericPad) { out.insert(.numericPad) }
        return out
    }

    // IOKit NX_DEVICELALTKEYMASK (0x20) / NX_DEVICERALTKEYMASK (0x40) disambiguate Left vs Right Option in flagsChanged.
    private static func isRightOptionActive(modifiers: NSEvent.ModifierFlags, rawDeviceFlags: UInt) -> Bool {
        if (rawDeviceFlags & 0x60) != 0 {
            return (rawDeviceFlags & 0x40) != 0
        }
        return modifiers.contains(.option)
    }

    // IOKit NX_DEVICELCMDKEYMASK (0x08) / NX_DEVICERCMDKEYMASK (0x10) disambiguate Left vs Right Command in flagsChanged.
    private static func isRightCommandActive(modifiers: NSEvent.ModifierFlags, rawDeviceFlags: UInt) -> Bool {
        if (rawDeviceFlags & 0x18) != 0 {
            return (rawDeviceFlags & 0x10) != 0
        }
        return modifiers.contains(.command)
    }
}
