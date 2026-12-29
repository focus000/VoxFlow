import AppKit
@preconcurrency import Carbon.HIToolbox
import Foundation
@preconcurrency import InputMethodKit
import RustCoreBridge
import os

/// Native macOS `InputMethodKit` controller (`/Library/Input Methods/VoxFlow.app`) supporting inline ghost `MarkedText`, `0 ms` zero-clipboard `insertText`, Two-Stage `⌘Z` Undo, and 15-second implicit lexicon learning.
@objc(VoxFlowIMKController)
public final class VoxFlowIMKController: IMKInputController, @unchecked Sendable {
    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "IMKController")

    private var hasActivePreedit: Bool = false
    private var lastCommittedRange: NSRange?
    private var lastCommittedText: String = ""
    private var lastCommitMillis: MonotonicMillis = MonotonicMillis(0)
    private var commitWasSecureField: Bool = false
    private var postCommitWatchTimer: DispatchSourceTimer?
    private var lastObservedSurroundingText: String = ""

    public override init!(server: IMKServer!, delegate: Any!, client inputClient: Any!) {
        super.init(server: server, delegate: delegate, client: inputClient)
    }

    deinit {
        postCommitWatchTimer?.cancel()
    }

    public override func activateServer(_ sender: Any!) {
        super.activateServer(sender)
        MainActor.assumeIsolated {
            VoxFlowCoordinator.shared.registerActiveIMKController(self)
        }
    }

    public override func deactivateServer(_ sender: Any!) {
        MainActor.assumeIsolated {
            _ = clearInlinePreedit()
            stopPostCommitWatcher()
            VoxFlowCoordinator.shared.unregisterActiveIMKController(self)
        }
        super.deactivateServer(sender)
    }

    public override func recognizedEvents(_ sender: Any!) -> Int {
        let mask: NSEvent.EventTypeMask = [.keyDown, .keyUp, .flagsChanged]
        return Int(mask.rawValue)
    }

    public override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        guard let event else { return false }
        let eventType = event.type
        let keyCode = event.keyCode
        let modifierFlags = event.modifierFlags
        let timestamp = event.timestamp
        let isRepeat = (eventType == .keyDown) ? event.isARepeat : false
        return MainActor.assumeIsolated {
            VoxFlowCoordinator.shared.registerActiveIMKController(self)
            return VoxFlowCoordinator.shared.globalTrigger.processExtractedEvent(
                type: eventType,
                keyCode: keyCode,
                modifierFlags: modifierFlags,
                timestamp: timestamp,
                isRepeat: isRepeat
            )
        }
    }

    /// Streams intermediate ASR ghost tokens inline at the editor caret with a `1px` dotted translucent underline (`opacity: 0.72`).
    @MainActor
    public func setInlinePreedit(_ preeditText: String) -> Bool {
        guard let textClient = activeTextClient() else { return false }
        if preeditText.isEmpty {
            return clearInlinePreedit()
        }

        let underlineStyle = NSUnderlineStyle.single.rawValue | NSUnderlineStyle.patternDot.rawValue
        let inkColor = NSColor.labelColor.withAlphaComponent(0.72)
        let attributes: [NSAttributedString.Key: Any] = [
            .underlineStyle: underlineStyle,
            .underlineColor: inkColor,
            .foregroundColor: inkColor
        ]
        let attributed = NSAttributedString(string: preeditText, attributes: attributes)
        let utf16Len = (preeditText as NSString).length

        textClient.setMarkedText(
            attributed,
            selectionRange: NSRange(location: utf16Len, length: 0),
            replacementRange: NSRange(location: NSNotFound, length: 0)
        )
        hasActivePreedit = true
        return true
    }

    /// Clears any active inline IME composition buffer (`INVARIANT ZeroOrphanPreedit`).
    @MainActor
    public func clearInlinePreedit() -> Bool {
        guard let textClient = activeTextClient() else {
            hasActivePreedit = false
            return true
        }
        if hasActivePreedit {
            textClient.setMarkedText(
                "",
                selectionRange: NSRange(location: 0, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: 0)
            )
            hasActivePreedit = false
        }
        return true
    }

    /// Atomically commits polished UTF-8 text in `0 ms` without touching `NSPasteboard` (`INVARIANT ClipboardIntegrity`).
    @MainActor
    public func commitInlineText(_ committedText: String, replaceSelection: Bool) -> Bool {
        guard let textClient = activeTextClient() else { return false }
        let clientPID = resolveClientPID(for: textClient)
        let isSecure = AXContextInjector.isSecureEventInputActive(forTargetPID: clientPID)
        let currentSelection = textClient.selectedRange()
        let commitOrigin = (currentSelection.location != NSNotFound && currentSelection.location >= 0)
            ? currentSelection.location
            : 0
        let replacementRange = (replaceSelection && currentSelection.location != NSNotFound && currentSelection.length > 0)
            ? currentSelection
            : NSRange(location: NSNotFound, length: 0)

        textClient.insertText(committedText, replacementRange: replacementRange)
        hasActivePreedit = false

        let utf16Count = (committedText as NSString).length
        let recordedRange = NSRange(location: commitOrigin, length: utf16Count)
        self.lastCommittedRange = recordedRange
        self.lastCommittedText = committedText
        self.lastCommitMillis = .now()
        self.commitWasSecureField = isSecure

        if !isSecure && utf16Count > 0 {
            startPostCommitWatcher(committedRange: recordedRange, initialText: committedText)
        } else {
            stopPostCommitWatcher()
        }
        return true
    }

    /// Executes Two-Stage `⌘Z` Undo (`<= 4 s`): replaces `oldText` (`polished` or `raw`) with `newText` (`raw` or `""`) in place.
    @MainActor
    public func replaceLastCommittedSpan(oldText: String, newText: String) -> Bool {
        guard let textClient = activeTextClient() else { return false }
        let oldUTF16Len = (oldText as NSString).length
        guard oldUTF16Len > 0 else { return false }

        var targetRange: NSRange?
        if let saved = lastCommittedRange, saved.location != NSNotFound {
            let candidateRange = NSRange(location: saved.location, length: oldUTF16Len)
            if let existing = textClient.attributedSubstring(from: candidateRange)?.string,
               existing == oldText
            {
                targetRange = candidateRange
            }
        }

        if targetRange == nil {
            let caret = textClient.selectedRange()
            if caret.location != NSNotFound && caret.location >= oldUTF16Len {
                let backwardRange = NSRange(location: caret.location - oldUTF16Len, length: oldUTF16Len)
                if let existing = textClient.attributedSubstring(from: backwardRange)?.string,
                   existing == oldText
                {
                    targetRange = backwardRange
                }
            }
        }

        guard let validRange = targetRange else {
            logger.debug("Unable to locate exact committed span for Two-Stage Undo")
            return false
        }

        textClient.insertText(newText, replacementRange: validRange)
        let newUTF16Len = (newText as NSString).length
        if newUTF16Len > 0 {
            lastCommittedRange = NSRange(location: validRange.location, length: newUTF16Len)
            lastCommittedText = newText
        } else {
            lastCommittedRange = nil
            lastCommittedText = ""
            stopPostCommitWatcher()
        }
        return true
    }

    /// Builds a complete `EditorContextSnapshot` from `IMKTextInput` (`bundleIdentifier`, `selectedRange`, `attributedSubstring`, `firstRect`, and `IsSecureEventInputEnabled`).
    @MainActor
    public func captureEditorContext() -> EditorContextSnapshot {
        guard let textClient = activeTextClient() else {
            return EditorContextSnapshot(
                isSecureField: AXContextInjector.isSystemSecureInputActive(),
                supportsInlinePreedit: false
            )
        }

        let bundleID = textClient.bundleIdentifier() ?? ""
        let matchingApp = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first
        let secureField = AXContextInjector.isSecureEventInputActive(forTargetPID: matchingApp?.processIdentifier)
        let appName = matchingApp?.localizedName ?? ""
        let selRange = textClient.selectedRange()

        var selectedText: String?
        var cursorBefore = ""
        var cursorAfter = ""
        var caretRect: CGRect?

        if !secureField && selRange.location != NSNotFound && selRange.location >= 0 {
            if selRange.length > 0,
               let sub = textClient.attributedSubstring(from: selRange)?.string,
               !sub.isEmpty
            {
                selectedText = sub
            }

            let beforeStart = max(0, selRange.location - 256)
            let beforeLen = selRange.location - beforeStart
            if beforeLen > 0,
               let beforeAttr = textClient.attributedSubstring(from: NSRange(location: beforeStart, length: beforeLen))
            {
                cursorBefore = beforeAttr.string
            }

            let afterStart = selRange.location + max(0, selRange.length)
            if let afterAttr = textClient.attributedSubstring(from: NSRange(location: afterStart, length: 128)) {
                cursorAfter = afterAttr.string
            }

            var actualRange = NSRange(location: 0, length: 0)
            let rect = textClient.firstRect(
                forCharacterRange: NSRange(location: selRange.location, length: 0),
                actualRange: &actualRange
            )
            if !rect.isNull && rect != .zero {
                caretRect = rect
            }
        }

        let (profile, langHint) = AXContextInjector.classifyProfile(
            bundleID: bundleID,
            windowTitle: "",
            selectedText: secureField ? nil : selectedText
        )

        return EditorContextSnapshot(
            profile: profile,
            chineseScript: .auto,
            appName: appName,
            appBundleID: bundleID,
            windowTitle: "",
            localeIdentifier: Locale.current.identifier,
            languageHint: langHint,
            cursorBefore: secureField ? "" : cursorBefore,
            cursorAfter: secureField ? "" : cursorAfter,
            selectedText: secureField ? nil : selectedText,
            screenContext: nil,
            isSecureField: secureField,
            supportsInlinePreedit: !secureField,
            caretScreenRect: caretRect
        )
    }

    @MainActor
    private func startPostCommitWatcher(committedRange: NSRange, initialText: String) {
        stopPostCommitWatcher()
        lastObservedSurroundingText = initialText
        let watchStartedAt = MonotonicMillis.now()

        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now() + 0.75, repeating: 0.75)
        timer.setEventHandler { [weak self] in
            MainActor.assumeIsolated {
                self?.pollPostCommitSurroundingDiff(
                    committedOrigin: committedRange.location,
                    initialLength: committedRange.length,
                    startedAt: watchStartedAt
                )
            }
        }
        timer.resume()
        self.postCommitWatchTimer = timer
    }

    @MainActor
    private func pollPostCommitSurroundingDiff(
        committedOrigin: Int,
        initialLength: Int,
        startedAt: MonotonicMillis
    ) {
        let now = MonotonicMillis.now()
        let elapsedMs = now.rawValue >= startedAt.rawValue ? (now.rawValue - startedAt.rawValue) : 16_000
        let clientPID = activeTextClient().flatMap { resolveClientPID(for: $0) }
        if elapsedMs > 15_500 || commitWasSecureField || AXContextInjector.isSecureEventInputActive(forTargetPID: clientPID) {
            stopPostCommitWatcher()
            return
        }
        guard VoxFlowCoordinator.shared.sessionStateTag == .committedWatch,
              let textClient = activeTextClient()
        else {
            stopPostCommitWatcher()
            return
        }

        let currentSel = textClient.selectedRange()
        let probeEnd: Int
        if currentSel.location != NSNotFound && currentSel.location >= committedOrigin {
            probeEnd = max(committedOrigin + initialLength, min(committedOrigin + initialLength + 48, currentSel.location + 24))
        } else {
            probeEnd = committedOrigin + initialLength + 24
        }
        let probeRange = NSRange(location: max(0, committedOrigin), length: max(1, probeEnd - committedOrigin))
        guard let currentText = textClient.attributedSubstring(from: probeRange)?.string,
              !currentText.isEmpty,
              currentText != lastObservedSurroundingText
        else {
            return
        }

        lastObservedSurroundingText = currentText
        VoxFlowCoordinator.shared.observePostCommitSurroundingEdit(currentText, at: now)
    }

    /// Returns `true` iff this `IMKInputController`'s client application is currently the frontmost external app.
    @MainActor
    public func matchesFrontmostApplication() -> Bool {
        let frontApp = NSWorkspace.shared.frontmostApplication
        if AXContextInjector.isCurrentProcess(pid: frontApp?.processIdentifier) {
            return false
        }
        guard let textClient = activeTextClient() else {
            return false
        }
        guard let clientBundle = textClient.bundleIdentifier(), !clientBundle.isEmpty,
              let frontBundle = frontApp?.bundleIdentifier, !frontBundle.isEmpty
        else {
            return true
        }
        return clientBundle == frontBundle
    }

    @MainActor
    public func stopPostCommitWatcher() {
        postCommitWatchTimer?.cancel()
        postCommitWatchTimer = nil
    }

    @MainActor
    private func activeTextClient() -> (any IMKTextInput)? {
        client()
    }

    @MainActor
    private func resolveClientPID(for textClient: any IMKTextInput) -> pid_t? {
        guard let bundleID = textClient.bundleIdentifier(), !bundleID.isEmpty else {
            return NSWorkspace.shared.frontmostApplication?.processIdentifier
        }
        return NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first?.processIdentifier
    }
}
