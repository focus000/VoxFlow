import AppKit
@preconcurrency import ApplicationServices
@preconcurrency import Carbon.HIToolbox
import Foundation
import RustCoreBridge
import os

/// Snapshot of a single `NSPasteboardItem` saved prior to a guarded fallback paste transaction.
private struct SavedPasteboardItem: Sendable {
    let payloadsByType: [(NSPasteboard.PasteboardType, Data)]
}

/// `AXUIElement` active-editor context reader, secure-field detector, and `changeCount`-guarded `500 ms`-mutex fallback injector.
@MainActor
public final class AXContextInjector {
    public static let pasteMutexDurationSeconds: TimeInterval = 0.500
    public static let clipboardRestoreDelaySeconds: TimeInterval = 0.180

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "AXInjector")
    private var pasteMutexLockedUntil: MonotonicMillis = MonotonicMillis(0)

    public init() {}

    /// True when the user granted macOS Accessibility (`AXIsProcessTrusted()`) for global `Fn` outside `IMKInputController`.
    public var isAccessibilityTrusted: Bool {
        AXIsProcessTrusted()
    }

    /// Prompts macOS System Settings -> Privacy & Security -> Accessibility only when explicitly requested from the welcome card.
    public func requestAccessibilityPrompt() {
        // kAXTrustedCheckOptionPrompt CFString key triggers the system Accessibility trust sheet.
        let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
        _ = AXIsProcessTrustedWithOptions(options)
    }

    /// Checks Carbon `IsSecureEventInputEnabled()` (`break-ui` #11) to detect active password / `sudo` fields system-wide.
    nonisolated public static func isSystemSecureInputActive() -> Bool {
        IsSecureEventInputEnabled()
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
        let appName = frontApp?.localizedName ?? ""
        let bundleID = frontApp?.bundleIdentifier ?? ""
        var secureField = Self.isSystemSecureInputActive()
        var windowTitle = ""
        var selectedText: String?
        var cursorBefore = ""
        var cursorAfter = ""

        if AXIsProcessTrusted() {
            let systemWide = AXUIElementCreateSystemWide()
            if let focusedElement = copyAXElementAttribute(systemWide, attribute: kAXFocusedUIElementAttribute) {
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

                if let win = copyAXElementAttribute(focusedElement, attribute: kAXWindowAttribute),
                   let title = copyAXStringAttribute(win, attribute: kAXTitleAttribute)
                {
                    windowTitle = title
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
            chineseScript: inferChineseScriptFromLocale(),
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
        guard AXIsProcessTrusted(), !Self.isSystemSecureInputActive() else {
            return nil
        }
        let systemWide = AXUIElementCreateSystemWide()
        guard let focusedElement = copyAXElementAttribute(systemWide, attribute: kAXFocusedUIElementAttribute),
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

    /// Tier-2 direct Accessibility commit via `kAXSelectedTextAttribute` (zero `NSPasteboard` touch).
    public func tryCommitViaAccessibility(_ text: String) -> Bool {
        guard AXIsProcessTrusted() else { return false }
        let systemWide = AXUIElementCreateSystemWide()
        guard let focusedElement = copyAXElementAttribute(systemWide, attribute: kAXFocusedUIElementAttribute) else {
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
        let writeErr = AXUIElementSetAttributeValue(
            focusedElement,
            kAXSelectedTextAttribute as CFString,
            text as CFTypeRef
        )
        return writeErr == .success
    }

    /// Tier-3 `NSPasteboard.general.changeCount`-guarded `500 ms`-mutex fallback paste (`break-ui` #14).
    public func commitViaGuardedPasteboard(_ text: String, synthesizeCommandV: Bool = true) -> Bool {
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
        guard pasteboard.setString(text, forType: .string) else {
            pasteMutexLockedUntil = MonotonicMillis(0)
            return false
        }
        let ourChangeCount = pasteboard.changeCount

        guard synthesizeCommandV, AXIsProcessTrusted() else {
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

    // NSPasteboard.changeCount increments on every external Cmd+C; aborting restore when changeCount != expectedChangeCount preserves concurrent user copies (break-ui #14).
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
        guard let source = CGEventSource(stateID: .combinedSessionState),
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

    private func inferChineseScriptFromLocale() -> VoxChineseScriptTag {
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
