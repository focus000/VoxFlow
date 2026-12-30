import AppKit
@preconcurrency import ApplicationServices
@preconcurrency import Carbon.HIToolbox
import Darwin
import Foundation
import RustCoreBridge
import os

private struct SavedPasteboardItem: Sendable {
    let payloadsByType: [(NSPasteboard.PasteboardType, Data)]
}

/// `AXUIElement` active-editor context reader, secure-field detector, and `changeCount`-guarded `500 ms`-mutex fallback injector.
@MainActor
public final class AXContextInjector {
    public static let pasteMutexDurationSeconds: TimeInterval = 0.500
    public static let clipboardRestoreDelaySeconds: TimeInterval = 0.300
    public static let axMessagingTimeoutSeconds: Float = 0.08

    internal var simulateSelfPIDFrontmost: Bool = false
    internal var simulateAccessibilityUntrusted: Bool = false
    internal var simulatedSecureFieldOverride: Bool?
    internal var simulatedFrontApp: (localizedName: String, bundleIdentifier: String, processIdentifier: pid_t)?

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "AXInjector")
    private var pasteMutexLockedUntil: MonotonicMillis = MonotonicMillis(0)

    public init() {}

    /// True when the user granted macOS Accessibility (`AXIsProcessTrusted()`) for auto-paste and focused editor inspection.
    public var isAccessibilityTrusted: Bool {
        !simulateAccessibilityUntrusted && AXIsProcessTrusted()
    }

    /// True when `VoxFlowMac` itself owns the active frontmost window, requiring `0 ms` in-process access instead of `AXUIElement` Mach IPC.
    public var isSelfProcessFocused: Bool {
        if simulateSelfPIDFrontmost {
            return true
        }
        let selfPID = ProcessInfo.processInfo.processIdentifier
        if NSWorkspace.shared.frontmostApplication?.processIdentifier == selfPID {
            return true
        }
        if NSApp?.isActive == true || NSApp?.keyWindow != nil {
            return true
        }
        return false
    }

    /// Returns `true` when `pid` matches the running `VoxFlowMac` process identifier.
    nonisolated public static func isCurrentProcess(pid: pid_t?) -> Bool {
        guard let pid else { return false }
        return pid == ProcessInfo.processInfo.processIdentifier
    }

    /// Builds an in-process `EditorContextSnapshot` for `VoxFlow`'s own Welcome / Test Pad window in `0 ms` with zero `AXUIElement` IPC.
    nonisolated public static func makeInProcessSelfContextSnapshot(
        cursorBefore: String = "",
        selectedText: String? = nil,
        isSecureField: Bool? = nil,
        supportsInlinePreedit: Bool = false
    ) -> EditorContextSnapshot {
        let bundleID = Bundle.main.bundleIdentifier ?? "com.voxflow.inputmethod.macos"
        let secureField = isSecureField ?? isSecureEventInputActive(
            forTargetPID: ProcessInfo.processInfo.processIdentifier
        )
        let cleanSelected = secureField ? nil : selectedText
        let (profile, _) = classifyProfile(
            bundleID: bundleID,
            windowTitle: "Welcome to VoxFlow",
            selectedText: cleanSelected
        )
        return EditorContextSnapshot(
            profile: profile,
            chineseScript: inferChineseScriptFromLocaleStatic(),
            appName: "VoxFlow",
            appBundleID: bundleID,
            windowTitle: "Welcome to VoxFlow",
            localeIdentifier: Locale.current.identifier,
            languageHint: nil,
            cursorBefore: secureField ? "" : cursorBefore,
            cursorAfter: "",
            selectedText: cleanSelected,
            screenContext: nil,
            isSecureField: secureField,
            supportsInlinePreedit: !secureField && supportsInlinePreedit,
            caretScreenRect: nil
        )
    }

    /// Prompts macOS System Settings -> Privacy & Security -> Accessibility and deep-links to the Accessibility pane when untrusted.
    public func requestAccessibilityPrompt() {
        let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
        let trusted = AXIsProcessTrustedWithOptions(options)
        if !trusted,
           let settingsURL = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        {
            NSWorkspace.shared.open(settingsURL)
        }
    }

    nonisolated private static let secureHolderMemoTTLNanoseconds: UInt64 = 5_000_000
    nonisolated private static let secureHolderMemo = OSAllocatedUnfairLock<
        (checkedAtNanos: UInt64, holderPID: pid_t?)
    >(initialState: (0, nil))

    /// Returns the process identifier holding WindowServer `kCGSSessionSecureInputPID` when Carbon Secure Event Input is active.
    nonisolated public static func currentSecureEventInputHolderPID() -> pid_t? {
        guard IsSecureEventInputEnabled() else {
            secureHolderMemo.withLock { state in
                state = (0, nil)
            }
            return nil
        }
        let nowNanos = DispatchTime.now().uptimeNanoseconds
        if let cached = secureHolderMemo.withLock({ state -> pid_t?? in
            if state.checkedAtNanos > 0,
               nowNanos >= state.checkedAtNanos,
               (nowNanos - state.checkedAtNanos) < secureHolderMemoTTLNanoseconds
            {
                return .some(state.holderPID)
            }
            return nil
        }) {
            return cached
        }

        let resolvedPID: pid_t? = {
            if let sessionDict = CGSessionCopyCurrentDictionary() as? [String: Any],
               let number = sessionDict["kCGSSessionSecureInputPID"] as? NSNumber
            {
                let pid = pid_t(number.int32Value)
                return pid > 0 ? pid : nil
            }
            return nil
        }()
        let stampedNanos = DispatchTime.now().uptimeNanoseconds
        secureHolderMemo.withLock { state in
            state = (stampedNanos, resolvedPID)
        }
        return resolvedPID
    }

    nonisolated private static func isLoginWindowProcess(pid: pid_t) -> Bool {
        guard pid > 0 else { return false }
        var buffer = [UInt8](repeating: 0, count: Int(MAXPATHLEN) * 4)
        let length = buffer.withUnsafeMutableBytes { rawBuffer -> Int32 in
            guard let baseAddress = rawBuffer.baseAddress else { return 0 }
            return proc_pidpath(pid, baseAddress, UInt32(rawBuffer.count))
        }
        if length > 0 {
            let path = String(decoding: buffer.prefix(Int(length)), as: UTF8.self)
            return path == "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow"
        }
        return NSRunningApplication(processIdentifier: pid)?.bundleIdentifier == "com.apple.loginwindow"
    }

    // macOS WindowServer quirk: com.apple.loginwindow can retain kCGSSessionSecureInputPID after screen unlock; treat loginwindow as active only when loginwindow itself is targeted, and fail closed for every other holder PID (SecurityAgent, browser helpers, password managers, terminals).
    /// Checks whether Carbon Secure Event Input (`break-ui` #11) is active for `targetPID`.
    nonisolated public static func isSecureEventInputActive(forTargetPID targetPID: pid_t?) -> Bool {
        guard IsSecureEventInputEnabled() else {
            return false
        }
        guard let holderPID = currentSecureEventInputHolderPID() else {
            return true
        }
        if isLoginWindowProcess(pid: holderPID) {
            if let targetPID, targetPID > 0 {
                return holderPID == targetPID
            }
            let frontBundleID = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
            return frontBundleID == "com.apple.loginwindow"
        }
        return true
    }

    /// Checks Carbon `IsSecureEventInputEnabled()` (`break-ui` #11) against the active frontmost application.
    nonisolated public static func isSystemSecureInputActive() -> Bool {
        isSecureEventInputActive(
            forTargetPID: NSWorkspace.shared.frontmostApplication?.processIdentifier
        )
    }

    /// Classifies an application bundle identifier, window title, and optional selected text into `VoxContextProfileTag`.
    nonisolated public static func classifyProfile(
        bundleID: String,
        windowTitle: String,
        selectedText: String?
    ) -> (profile: VoxContextProfileTag, languageHint: String?) {
        if let selected = selectedText, !selected.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return (.selectedTextCommand, nil)
        }

        let lowerBundle = bundleID.lowercased()
        let lowerTitle = windowTitle.lowercased()

        let terminalBundles: Set<String> = [
            "com.apple.terminal",
            "com.googlecode.iterm2",
            "com.mitchellh.ghostty",
            "dev.warp.warp-stable",
            "net.kovidgoyal.kitty",
            "org.alacritty",
            "io.alacritty",
            "com.github.wez.wezterm"
        ]
        if terminalBundles.contains(lowerBundle) {
            return (.terminalCli, nil)
        }

        let idePrefixes = [
            "com.apple.dt.xcode",
            "com.microsoft.vscode",
            "com.todesktop.230313mzl4w4u92",
            "dev.zed.zed",
            "com.jetbrains.",
            "com.sublimetext.",
            "com.panic.nova"
        ]
        if idePrefixes.contains(where: { lowerBundle.hasPrefix($0) }) {
            return (.codeIde, inferProgrammingLanguage(fromWindowTitle: lowerTitle))
        }

        let emailBundles: Set<String> = [
            "com.apple.mail",
            "com.microsoft.outlook",
            "com.readdle.smartemail-mac",
            "com.superhuman.mail"
        ]
        if emailBundles.contains(lowerBundle) || lowerTitle.contains("gmail") || lowerTitle.contains("inbox") {
            return (.email, nil)
        }

        let chatBundles: Set<String> = [
            "com.tinyspeck.slackmacgap",
            "com.tencent.xinwechat",
            "ru.keepcoder.telegram",
            "com.apple.mobilesms",
            "com.hnc.discord",
            "com.bytedance.feishu"
        ]
        if chatBundles.contains(lowerBundle) {
            return (.chatMessaging, nil)
        }

        return (.proseDocument, nil)
    }

    /// Reads the focused element via `AXUIElementCreateSystemWide()` when triggered globally outside `IMKInputController`.
    public func snapshotFocusedAppContext() -> EditorContextSnapshot {
        let frontApp = NSWorkspace.shared.frontmostApplication
        let resolvedPID = simulatedFrontApp?.processIdentifier ?? frontApp?.processIdentifier
        if simulateSelfPIDFrontmost || (simulatedFrontApp == nil && (Self.isCurrentProcess(pid: resolvedPID) || isSelfProcessFocused)) {
            return snapshotInProcessSelfEditorContext()
        }

        let appName = simulatedFrontApp?.localizedName ?? frontApp?.localizedName ?? ""
        let bundleID = simulatedFrontApp?.bundleIdentifier ?? frontApp?.bundleIdentifier ?? ""
        var secureField = simulatedSecureFieldOverride ?? Self.isSecureEventInputActive(forTargetPID: resolvedPID)
        var windowTitle = ""
        var selectedText: String?
        var cursorBefore = ""
        var cursorAfter = ""

        if isAccessibilityTrusted {
            let systemWide = makeTimedSystemWideElement()
            if let focusedElement = copyExternalFocusedElement(from: systemWide) {
                if let role = copyAXStringAttribute(focusedElement, attribute: kAXRoleAttribute),
                   role == "AXSecureTextField"
                {
                    secureField = true
                }
                if let subrole = copyAXStringAttribute(focusedElement, attribute: kAXSubroleAttribute),
                   subrole == kAXSecureTextFieldSubrole
                {
                    secureField = true
                }

                if let win = copyAXElementAttribute(focusedElement, attribute: kAXWindowAttribute) {
                    _ = AXUIElementSetMessagingTimeout(win, Self.axMessagingTimeoutSeconds)
                    if let title = copyAXStringAttribute(win, attribute: kAXTitleAttribute) {
                        windowTitle = title
                    }
                }

                if !secureField {
                    if let sel = copyAXStringAttribute(focusedElement, attribute: kAXSelectedTextAttribute),
                       !sel.isEmpty
                    {
                        selectedText = sel
                    }
                    if let fullValue = copyAXStringAttribute(focusedElement, attribute: kAXValueAttribute),
                       !fullValue.isEmpty
                    {
                        let nsValue = fullValue as NSString
                        let selRange = copyAXSelectedRange(focusedElement) ?? NSRange(location: nsValue.length, length: 0)
                        let safeLoc = min(max(0, selRange.location), nsValue.length)
                        let beforeStart = max(0, safeLoc - 256)
                        cursorBefore = nsValue.substring(with: NSRange(location: beforeStart, length: safeLoc - beforeStart))

                        let afterStart = min(nsValue.length, safeLoc + max(0, selRange.length))
                        let afterLen = min(128, nsValue.length - afterStart)
                        if afterLen > 0 {
                            cursorAfter = nsValue.substring(with: NSRange(location: afterStart, length: afterLen))
                        }
                    }
                }
            }
        }

        let (profile, langHint) = Self.classifyProfile(
            bundleID: bundleID,
            windowTitle: windowTitle,
            selectedText: secureField ? nil : selectedText
        )

        return EditorContextSnapshot(
            profile: profile,
            chineseScript: Self.inferChineseScriptFromLocaleStatic(),
            appName: appName,
            appBundleID: bundleID,
            windowTitle: windowTitle,
            localeIdentifier: Locale.current.identifier,
            languageHint: langHint,
            cursorBefore: secureField ? "" : cursorBefore,
            cursorAfter: secureField ? "" : cursorAfter,
            selectedText: secureField ? nil : selectedText,
            screenContext: nil,
            isSecureField: secureField,
            supportsInlinePreedit: false,
            caretScreenRect: nil
        )
    }

    /// Reads current surrounding text from the focused `AXUIElement` during the 15-second post-commit lexicon watch window.
    public func readFocusedValueSlice(maxCharacters: Int = 512) -> String? {
        guard !isSelfProcessFocused, isAccessibilityTrusted, !Self.isSystemSecureInputActive() else {
            return nil
        }
        let systemWide = makeTimedSystemWideElement()
        guard let focusedElement = copyExternalFocusedElement(from: systemWide),
              let value = copyAXStringAttribute(focusedElement, attribute: kAXValueAttribute),
              !value.isEmpty
        else {
            return nil
        }
        if value.count <= maxCharacters {
            return value
        }
        return String(value.suffix(maxCharacters))
    }

    nonisolated private static func shouldBypassDirectAXInsertion(bundleID: String) -> Bool {
        let low = bundleID.lowercased()
        if low.isEmpty {
            return false
        }
        let nonNativePrefixes = [
            "com.apple.terminal",
            "com.googlecode.iterm2",
            "com.mitchellh.ghostty",
            "dev.warp.",
            "net.kovidgoyal.kitty",
            "org.alacritty",
            "io.alacritty",
            "com.github.wez.wezterm",
            "com.microsoft.vscode",
            "com.todesktop.",
            "dev.zed.zed",
            "com.jetbrains.",
            "com.sublimetext.",
            "com.tinyspeck.slackmacgap",
            "com.tencent.xinwechat",
            "ru.keepcoder.telegram",
            "com.hnc.discord",
            "com.bytedance.feishu",
            "com.google.chrome",
            "company.thebrowser.browser",
            "org.mozilla.firefox",
            "com.microsoft.edgemac",
            "com.apple.safari",
            "md.obsidian",
            "notion.id",
            "com.linear"
        ]
        return nonNativePrefixes.contains { low.hasPrefix($0) }
    }

    /// Tier-2 direct Accessibility commit via `kAXSelectedTextAttribute` (zero `NSPasteboard` touch).
    public func tryCommitViaAccessibility(_ text: String) -> Bool {
        if isSelfProcessFocused {
            if let textView = NSApp?.keyWindow?.firstResponder as? NSTextView, textView.isEditable {
                textView.insertText(text, replacementRange: textView.selectedRange())
                return true
            }
            return false
        }
        guard isAccessibilityTrusted else { return false }
        let frontBundle = simulatedFrontApp?.bundleIdentifier
            ?? NSWorkspace.shared.frontmostApplication?.bundleIdentifier
            ?? ""
        if Self.shouldBypassDirectAXInsertion(bundleID: frontBundle) {
            return false
        }
        let systemWide = makeTimedSystemWideElement()
        guard let focusedElement = copyExternalFocusedElement(from: systemWide) else {
            return false
        }
        if let role = copyAXStringAttribute(focusedElement, attribute: kAXRoleAttribute),
           role == "AXWebArea"
        {
            return false
        }
        var isSettable = DarwinBoolean(false)
        let checkErr = AXUIElementIsAttributeSettable(
            focusedElement,
            kAXSelectedTextAttribute as CFString,
            &isSettable
        )
        guard checkErr == .success, isSettable.boolValue else {
            return false
        }
        let preValue = copyAXStringAttribute(focusedElement, attribute: kAXValueAttribute)
        let preRange = copyAXSelectedRange(focusedElement)
        let writeErr = AXUIElementSetAttributeValue(
            focusedElement,
            kAXSelectedTextAttribute as CFString,
            text as CFTypeRef
        )
        guard writeErr == .success else {
            return false
        }
        if !text.isEmpty, (preValue != nil || preRange != nil) {
            let postValue = copyAXStringAttribute(focusedElement, attribute: kAXValueAttribute)
            let postRange = copyAXSelectedRange(focusedElement)
            if postValue == preValue && postRange == preRange {
                return false
            }
        }
        return true
    }

    /// Tier-3 `NSPasteboard.general.changeCount`-guarded `500 ms`-mutex fallback paste (`break-ui` #14).
    public func commitViaGuardedPasteboard(_ text: String, synthesizeCommandV: Bool = true) -> Bool {
        if synthesizeCommandV && !isAccessibilityTrusted {
            return false
        }
        let now = MonotonicMillis.now()
        if now < pasteMutexLockedUntil {
            logger.notice("Rejected concurrent fallback paste while 500 ms paste mutex is active")
            return false
        }
        let mutexMillis = UInt64(Self.pasteMutexDurationSeconds * 1_000.0)
        pasteMutexLockedUntil = MonotonicMillis(now.rawValue + mutexMillis)

        let pasteboard = NSPasteboard.general
        let snapshot = snapshotPasteboard(pasteboard)

        pasteboard.clearContents()
        let item = NSPasteboardItem()
        guard item.setString(text, forType: .string) else {
            pasteMutexLockedUntil = MonotonicMillis(0)
            return false
        }
        if synthesizeCommandV {
            let emptyMarker = Data()
            item.setData(emptyMarker, forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
            item.setData(emptyMarker, forType: NSPasteboard.PasteboardType("org.nspasteboard.AutoGeneratedType"))
        }
        guard pasteboard.writeObjects([item]) else {
            pasteMutexLockedUntil = MonotonicMillis(0)
            return false
        }
        let ourChangeCount = pasteboard.changeCount

        guard synthesizeCommandV else {
            pasteMutexLockedUntil = MonotonicMillis(0)
            return true
        }

        guard postCommandVKeyEvents() else {
            restorePasteboardIfUnchanged(pasteboard, expectedChangeCount: ourChangeCount, snapshot: snapshot)
            pasteMutexLockedUntil = MonotonicMillis(0)
            return false
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + Self.clipboardRestoreDelaySeconds) { [weak self] in
            MainActor.assumeIsolated {
                self?.restorePasteboardIfUnchanged(
                    NSPasteboard.general,
                    expectedChangeCount: ourChangeCount,
                    snapshot: snapshot
                )
            }
        }
        return true
    }

    private func snapshotPasteboard(_ pasteboard: NSPasteboard) -> [SavedPasteboardItem] {
        guard let items = pasteboard.pasteboardItems else { return [] }
        return items.map { item in
            let payloads: [(NSPasteboard.PasteboardType, Data)] = item.types.compactMap { pType in
                guard let data = item.data(forType: pType) else { return nil }
                return (pType, data)
            }
            return SavedPasteboardItem(payloadsByType: payloads)
        }
    }

    private func restorePasteboardIfUnchanged(
        _ pasteboard: NSPasteboard,
        expectedChangeCount: Int,
        snapshot: [SavedPasteboardItem]
    ) {
        guard pasteboard.changeCount == expectedChangeCount else {
            logger.debug("Skipped clipboard restore because user modified NSPasteboard mid-flight")
            return
        }
        pasteboard.clearContents()
        guard !snapshot.isEmpty else { return }
        let restoredItems: [NSPasteboardItem] = snapshot.map { saved in
            let item = NSPasteboardItem()
            for (pType, data) in saved.payloadsByType {
                item.setData(data, forType: pType)
            }
            return item
        }
        pasteboard.writeObjects(restoredItems)
    }

    private func postCommandVKeyEvents() -> Bool {
        guard let source = CGEventSource(stateID: .privateState),
              let keyDown = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: true),
              let keyUp = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(kVK_ANSI_V), keyDown: false)
        else {
            return false
        }
        keyDown.flags = .maskCommand
        keyUp.flags = .maskCommand
        keyDown.post(tap: .cghidEventTap)
        keyUp.post(tap: .cghidEventTap)
        return true
    }

    private func snapshotInProcessSelfEditorContext() -> EditorContextSnapshot {
        var cursorBefore = ""
        var selectedText: String?
        let responder = NSApp?.keyWindow?.firstResponder
        let responderIsSecure = simulatedSecureFieldOverride
            ?? ((responder is NSSecureTextField)
                || Self.isSecureEventInputActive(forTargetPID: ProcessInfo.processInfo.processIdentifier))
        if !responderIsSecure, let textView = responder as? NSTextView {
            let nsValue = textView.string as NSString
            let selRange = textView.selectedRange()
            if selRange.location != NSNotFound && selRange.location >= 0 {
                let safeLoc = min(selRange.location, nsValue.length)
                let beforeStart = max(0, safeLoc - 256)
                cursorBefore = nsValue.substring(with: NSRange(location: beforeStart, length: safeLoc - beforeStart))
                let safeLen = min(max(0, selRange.length), nsValue.length - safeLoc)
                if safeLen > 0 {
                    selectedText = nsValue.substring(with: NSRange(location: safeLoc, length: safeLen))
                }
            }
        }
        return Self.makeInProcessSelfContextSnapshot(
            cursorBefore: cursorBefore,
            selectedText: selectedText,
            isSecureField: responderIsSecure
        )
    }

    private func makeTimedSystemWideElement() -> AXUIElement {
        let systemWide = AXUIElementCreateSystemWide()
        _ = AXUIElementSetMessagingTimeout(systemWide, Self.axMessagingTimeoutSeconds)
        return systemWide
    }

    private func copyExternalFocusedElement(from systemWide: AXUIElement) -> AXUIElement? {
        guard let focused = copyAXElementAttribute(systemWide, attribute: kAXFocusedUIElementAttribute) else {
            return nil
        }
        var ownerPID: pid_t = 0
        if AXUIElementGetPid(focused, &ownerPID) == .success, Self.isCurrentProcess(pid: ownerPID) {
            return nil
        }
        _ = AXUIElementSetMessagingTimeout(focused, Self.axMessagingTimeoutSeconds)
        return focused
    }

    private func copyAXElementAttribute(_ element: AXUIElement, attribute: String) -> AXUIElement? {
        var rawValue: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(element, attribute as CFString, &rawValue)
        guard status == .success, let value = rawValue, CFGetTypeID(value) == AXUIElementGetTypeID() else {
            return nil
        }
        return (value as! AXUIElement)
    }

    private func copyAXStringAttribute(_ element: AXUIElement, attribute: String) -> String? {
        var rawValue: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(element, attribute as CFString, &rawValue)
        guard status == .success, let str = rawValue as? String else {
            return nil
        }
        return str
    }

    private func copyAXSelectedRange(_ element: AXUIElement) -> NSRange? {
        var rawValue: CFTypeRef?
        let status = AXUIElementCopyAttributeValue(
            element,
            kAXSelectedTextRangeAttribute as CFString,
            &rawValue
        )
        guard status == .success,
              let axValue = rawValue,
              CFGetTypeID(axValue) == AXValueGetTypeID()
        else {
            return nil
        }
        var cfRange = CFRange(location: 0, length: 0)
        guard AXValueGetValue(axValue as! AXValue, .cfRange, &cfRange) else {
            return nil
        }
        return NSRange(location: max(0, cfRange.location), length: max(0, cfRange.length))
    }

    nonisolated private static func inferChineseScriptFromLocaleStatic() -> VoxChineseScriptTag {
        let id = Locale.current.identifier.lowercased()
        if id.contains("hant-hk") || id.contains("zh_hk") {
            return .traditionalHK
        }
        if id.contains("hant") || id.contains("zh_tw") {
            return .traditionalTW
        }
        if id.contains("hans") || id.contains("zh_cn") {
            return .simplified
        }
        return .auto
    }

    nonisolated private static func inferProgrammingLanguage(fromWindowTitle lowerTitle: String) -> String? {
        let mappings: [(String, String)] = [
            (".swift", "swift"),
            (".rs", "rust"),
            (".py", "python"),
            (".ts", "typescript"),
            (".tsx", "typescript"),
            (".js", "javascript"),
            (".go", "go"),
            (".cpp", "cpp"),
            (".cc", "cpp"),
            (".h", "c")
        ]
        for (ext, lang) in mappings where lowerTitle.contains(ext) {
            return lang
        }
        return nil
    }
}
