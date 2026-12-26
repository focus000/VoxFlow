import Foundation
import VoxFlowSharedIPC
import os

#if canImport(UIKit) && canImport(SwiftUI)
import SwiftUI
import UIKit

#if canImport(AppIntents)
import AppIntents
#endif

/// `UIInputViewController` Custom Keyboard Extension (`< 24 MB` dirty RAM, `0.0pt` vertical key-grid shift).
@MainActor
public final class KeyboardViewController: UIInputViewController {
    private let logger = Logger(subsystem: "com.voxflow.ios.keyboard", category: "Controller")
    private let microTagger = InExtensionMicroTagger()
    private let lightHaptic = UIImpactFeedbackGenerator(style: .light)
    private let selectionHaptic = UISelectionFeedbackGenerator()

    private var sharedRing: VoxFlowSharedRing?
    private var partialObserver: DarwinNotificationObserver?
    private var commitObserver: DarwinNotificationObserver?
    private var heartbeatObserver: DarwinNotificationObserver?
    private var displayLink: CADisplayLink?
    private var heightConstraint: NSLayoutConstraint?
    private var hostingController: UIHostingController<VoxFlowKeyboardRootView>?

    private var interactionState: VoiceBarInteractionState = .idle
    private var composer = BilingualInputComposer()
    private var editWatcher = SurroundingEditWatcher()
    private var springAnimator = WaveformSpringAnimator()
    private var targetWaveformBars: NineBarVector = .idleFloor

    private var lastAppliedPartialGen: UInt64 = 0
    private var lastAppliedCommitGen: UInt64 = 0
    private var activeInlineMarkedText: String = ""
    private var usesTopBarGhostFallback: Bool = false
    private var latestGhostText: String = ""
    private var latestElapsedLabel: String = "0:00"
    private var lastDisplayTimestamp: CFTimeInterval = 0

    override public func viewDidLoad() {
        super.viewDidLoad()
        lightHaptic.prepare()
        selectionHaptic.prepare()
        connectSharedMemoryAndObservers()
        installKeyboardHierarchy()
        start120HzDisplayLink()
        reportDirtyFootprintToTelemetry()
    }

    override public func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let geo = currentGeometry()
        heightConstraint?.constant = CGFloat(geo.totalKeyboardHeightPt)
        refreshHostedSnapshot()
    }

    override public func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        clearInlinePreeditIfNeeded()
        displayLink?.invalidate()
        displayLink = nil
    }

    override public func didReceiveMemoryWarning() {
        super.didReceiveMemoryWarning()
        Task {
            await microTagger.unload()
        }
        reportDirtyFootprintToTelemetry()
    }

    override public func textDidChange(_ textInput: (any UITextInput)?) {
        super.textDidChange(textInput)
        let proxy = textDocumentProxy
        let isSecure = proxy.isSecureTextEntry ?? false
        let now = VoxFlowSharedRing.monotonicMillis()

        if let before = proxy.documentContextBeforeInput,
           let learned = editWatcher.observeContextChange(
               currentBeforeInput: before,
               isSecureField: isSecure,
               now: now
           ) {
            _ = sharedRing?.pushLexiconObservation(
                isSecureField: isSecure,
                original: learned.original,
                corrected: learned.corrected
            )
            publishContextCommand(.surroundingEdit, now: now)
        }
        refreshHostedSnapshot()
    }

    private func connectSharedMemoryAndObservers() {
        do {
            sharedRing = try VoxFlowSharedRing(createIfMissing: true)
        } catch {
            logger.error("Shared memory ring unavailable in extension")
        }

        partialObserver = DarwinNotificationObserver(channel: .partial) { [weak self] in
            Task { @MainActor [weak self] in
                self?.drainSharedMemoryUpdates()
            }
        }
        commitObserver = DarwinNotificationObserver(channel: .commit) { [weak self] in
            Task { @MainActor [weak self] in
                self?.drainSharedMemoryUpdates()
            }
        }
        heartbeatObserver = DarwinNotificationObserver(channel: .heartbeat) { [weak self] in
            Task { @MainActor [weak self] in
                self?.drainSharedMemoryUpdates()
            }
        }
    }

    private func installKeyboardHierarchy() {
        let geo = currentGeometry()
        let rootView = VoxFlowKeyboardRootView(
            model: buildRenderSnapshot(geometry: geo),
            actions: makeActions()
        )
        let host = UIHostingController(rootView: rootView)
        host.view.translatesAutoresizingMaskIntoConstraints = false
        host.view.backgroundColor = .clear

        addChild(host)
        view.addSubview(host.view)

        let hConstraint = view.heightAnchor.constraint(equalToConstant: CGFloat(geo.totalKeyboardHeightPt))
        hConstraint.priority = UILayoutPriority(999)

        NSLayoutConstraint.activate([
            hConstraint,
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor)
        ])

        host.didMove(toParent: self)
        self.heightConstraint = hConstraint
        self.hostingController = host
    }

    private func start120HzDisplayLink() {
        let link = CADisplayLink(target: self, selector: #selector(handleDisplayLinkFrame(_:)))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        self.displayLink = link
    }

    @objc private func handleDisplayLinkFrame(_ link: CADisplayLink) {
        let dt = lastDisplayTimestamp > 0 ? (link.timestamp - lastDisplayTimestamp) : (1.0 / 120.0)
        lastDisplayTimestamp = link.timestamp

        let now = VoxFlowSharedRing.monotonicMillis()
        applyReducerEvent(.timerTick(now: now))

        if let ring = sharedRing,
           case let .value(wave) = try? ring.readWaveform(maxRetries: 16),
           wave.frameSeq > 0 {
            targetWaveformBars = wave.bars
        } else if case .idle = interactionState {
            targetWaveformBars = .idleFloor
        }

        springAnimator.step(
            target: targetWaveformBars,
            dtSeconds: dt,
            reduceMotion: UIAccessibility.isReduceMotionEnabled
        )
        refreshHostedSnapshot()
    }

    private func drainSharedMemoryUpdates() {
        guard let ring = sharedRing else { return }
        if case let .value(wave) = try? ring.readWaveform(maxRetries: 32), wave.frameSeq > 0 {
            targetWaveformBars = wave.bars
        }

        guard case let .value(tx) = try? ring.readTranscript(maxRetries: 64) else {
            return
        }

        let now = VoxFlowSharedRing.monotonicMillis()
        let isNewCommit = tx.commitGen > lastAppliedCommitGen
        let isNewPartial = tx.partialGen > lastAppliedPartialGen

        if !tx.elapsedLabel.isEmpty {
            latestElapsedLabel = tx.elapsedLabel
        }

        if isNewPartial && !isNewCommit {
            lastAppliedPartialGen = tx.partialGen
            latestGhostText = tx.partialText
            applyStreamingGhostPreedit(tx.partialText)
        }

        if isNewCommit {
            lastAppliedCommitGen = tx.commitGen
            lastAppliedPartialGen = max(lastAppliedPartialGen, tx.partialGen)
            commitPolishedTextAtomically(
                tx.polishedCommitText,
                rawTranscript: tx.rawTranscript
            )
        }

        applyReducerEvent(
            .ipcTranscriptArrived(
                phase: tx.phase,
                sessionId: tx.sessionId,
                polishedCommit: tx.polishedCommitText,
                rawTranscript: tx.rawTranscript,
                undoStage: tx.undoStage,
                notice: tx.notice,
                isNewCommit: isNewCommit,
                now: now
            )
        )
        reportDirtyFootprintToTelemetry()
        refreshHostedSnapshot()
    }

    private func applyStreamingGhostPreedit(_ partial: String) {
        guard !partial.isEmpty else {
            clearInlinePreeditIfNeeded()
            return
        }
        let proxy = textDocumentProxy
        let beforeBeforeMark = proxy.documentContextBeforeInput ?? ""
        proxy.setMarkedText(
            partial,
            selectedRange: NSRange(location: partial.utf16.count, length: 0)
        )
        activeInlineMarkedText = partial

        let afterMark = proxy.documentContextBeforeInput ?? ""
        /* Legacy WebViews silently drop setMarkedText; detect and activate 2-line Voice Bar ghost preview. */
        if !hasFullAccess && afterMark == beforeBeforeMark && proxy.selectedText == nil {
            usesTopBarGhostFallback = true
        }
    }

    private func clearInlinePreeditIfNeeded() {
        if !activeInlineMarkedText.isEmpty {
            textDocumentProxy.unmarkText()
            activeInlineMarkedText = ""
        }
        latestGhostText = ""
    }

    private func commitPolishedTextAtomically(_ polished: String, rawTranscript: String) {
        let proxy = textDocumentProxy
        let isSecure = proxy.isSecureTextEntry ?? false
        if !activeInlineMarkedText.isEmpty {
            proxy.setMarkedText("", selectedRange: NSRange(location: 0, length: 0))
            proxy.unmarkText()
            activeInlineMarkedText = ""
        }
        latestGhostText = ""

        guard !polished.isEmpty else { return }
        let baselinePrefix = proxy.documentContextBeforeInput ?? ""
        proxy.insertText(polished)

        editWatcher.arm(
            beforeInputPriorToCommit: baselinePrefix,
            committedText: polished,
            isSecureField: isSecure,
            now: VoxFlowSharedRing.monotonicMillis()
        )
        if isSecure {
            logger.debug("Committed secure field dictation with history and lexicon bypassed")
        } else {
            logger.debug("Committed polished text raw=\(rawTranscript, privacy: .private) polished=\(polished, privacy: .private)")
        }
    }

    private func replaceTrailingDocumentText(oldText: String, newText: String) {
        let proxy = textDocumentProxy
        for _ in 0..<oldText.count {
            proxy.deleteBackward()
        }
        if !newText.isEmpty {
            proxy.insertText(newText)
        }
        editWatcher.clear()
    }

    private func applyReducerEvent(_ event: VoiceBarEvent) {
        let (nextState, effects) = VoiceBarReducer.step(state: interactionState, event: event)
        interactionState = nextState

        for effect in effects {
            switch effect {
            case .fireTouchDownHaptic:
                lightHaptic.impactOccurred()
                lightHaptic.prepare()
            case .fireSelectionSnapHaptic:
                selectionHaptic.selectionChanged()
                selectionHaptic.prepare()
            case let .sendIpcCommand(cmd, now):
                publishContextCommand(cmd, now: now)
            case .armColdContainingApp:
                handoffToColdContainingApp()
            case let .replaceDocumentText(oldText, newText):
                replaceTrailingDocumentText(oldText: oldText, newText: newText)
            case .clearInlinePreedit:
                clearInlinePreeditIfNeeded()
            }
        }
    }

    private func publishContextCommand(_ command: SharedIpcCommand, now: Millis) {
        guard let ring = sharedRing else { return }
        let proxy = textDocumentProxy
        let isSecure = proxy.isSecureTextEntry ?? false
        let selected = isSecure ? "" : (proxy.selectedText ?? "")
        let before = isSecure ? "" : (proxy.documentContextBeforeInput ?? "")
        let after = isSecure ? "" : (proxy.documentContextAfterInput ?? "")
        let (kbTypeTag, profile) = classifyProxyContext(proxy: proxy, hasSelection: !selected.isEmpty)

        let fieldContext = SharedFieldContext(
            timestamp: now,
            command: command,
            keyboardTypeTag: kbTypeTag,
            profile: profile,
            isSecureTextEntry: isSecure,
            supportsMarkedText: !usesTopBarGhostFallback,
            hasFullAccess: hasFullAccess,
            hostBundleId: Bundle.main.bundleIdentifier ?? "com.voxflow.ios.keyboard",
            beforeInput: before,
            afterInput: after,
            selectedText: selected
        )
        _ = ring.publishFieldContext(fieldContext, notifyDarwin: true)
    }

    private func handoffToColdContainingApp() {
        let proxy = textDocumentProxy
        let isSecure = proxy.isSecureTextEntry ?? false
        if !isSecure, let selected = proxy.selectedText, !selected.isEmpty {
            let (_, profile) = classifyProxyContext(proxy: proxy, hasSelection: true)
            Task { @MainActor in
                let cleaned = await microTagger.polishSelectedTextCold(selected, profile: profile)
                if !cleaned.isEmpty && cleaned != selected {
                    proxy.insertText(cleaned)
                }
            }
        }

        /* Cold iOS background audio session handoff (< 150 ms arm-and-return via URL scheme). */
        guard let armURL = URL(string: "voxflow://arm-session?autostart=1") else { return }
        var responder: UIResponder? = self
        let selector = sel_registerName("openURL:")
        while let current = responder {
            if current.responds(to: selector) {
                _ = current.perform(selector, with: armURL)
                break
            }
            responder = current.next
        }
    }

    private func classifyProxyContext(
        proxy: any UITextDocumentProxy,
        hasSelection: Bool
    ) -> (UInt32, SharedContextProfile) {
        if hasSelection {
            return (VF_IOS_KBTYPE_DEFAULT.rawValue, .selectedTextCommand)
        }
        switch proxy.keyboardType ?? .default {
        case .emailAddress:
            return (VF_IOS_KBTYPE_EMAIL.rawValue, .email)
        case .URL, .webSearch:
            return (VF_IOS_KBTYPE_URL.rawValue, .codeIde)
        case .twitter:
            return (VF_IOS_KBTYPE_TWITTER_CHAT.rawValue, .chatMessaging)
        case .asciiCapable:
            return (VF_IOS_KBTYPE_ASCII_CODE.rawValue, .proseDocument)
        case .numbersAndPunctuation, .numberPad, .decimalPad:
            return (VF_IOS_KBTYPE_NUMBERS.rawValue, .proseDocument)
        default:
            return (VF_IOS_KBTYPE_DEFAULT.rawValue, .proseDocument)
        }
    }

    private func currentGeometry() -> KeyboardGeometry {
        let width = view.bounds.width > 0 ? Double(view.bounds.width) : 390.0
        let screenBounds = view.window?.windowScene?.screen.bounds ?? CGRect(x: 0, y: 0, width: 390, height: 844)
        let isLandscape = screenBounds.width > screenBounds.height && width > 480.0
        return KeyboardGeometry(containerWidthPt: width, isLandscape: isLandscape)
    }

    private func buildRenderSnapshot(geometry: KeyboardGeometry) -> KeyboardRenderSnapshot {
        let proxy = textDocumentProxy
        let isSecure = proxy.isSecureTextEntry ?? false
        let hasSel = !(proxy.selectedText ?? "").isEmpty
        let (_, profile) = classifyProxyContext(proxy: proxy, hasSelection: hasSel)

        let returnTitle: String = switch interactionState {
        case .toggleToTalkCapturing, .handsFreeLocked:
            "Commit"
        default:
            switch proxy.returnKeyType ?? .default {
            case .send: "Send"
            case .search, .google, .yahoo: "Search"
            case .done: "Done"
            case .go: "Go"
            case .next: "Next"
            default: "return"
            }
        }

        return KeyboardRenderSnapshot(
            geometry: geometry,
            interactionState: interactionState,
            contextProfile: profile,
            plane: composer.plane,
            pinyinBuffer: composer.pinyinBuffer,
            pinyinCandidates: composer.candidates,
            isSecureTextEntry: isSecure,
            needsInputModeSwitchKey: needsInputModeSwitchKey,
            usesTopBarGhostFallback: usesTopBarGhostFallback,
            ghostText: latestGhostText,
            elapsedLabel: latestElapsedLabel,
            returnKeyTitle: returnTitle,
            waveformBars: springAnimator.positions
        )
    }

    private func refreshHostedSnapshot() {
        guard let host = hostingController else { return }
        let geo = currentGeometry()
        host.rootView = VoxFlowKeyboardRootView(
            model: buildRenderSnapshot(geometry: geo),
            actions: makeActions()
        )
    }

    private func reportDirtyFootprintToTelemetry() {
        let dirty = InExtensionMicroTagger.currentDirtyFootprintBytes()
        if dirty > 0 {
            sharedRing?.recordExtensionDirtyBytes(dirty)
        }
    }

    private func makeActions() -> KeyboardViewActions {
        KeyboardViewActions(
            onVoiceTouchDown: { [weak self] in
                guard let self else { return }
                let now = VoxFlowSharedRing.monotonicMillis()
                let warm = sharedRing?.isContainingAppWarm() ?? false
                applyReducerEvent(.pillTouchDown(now: now, isAppWarm: warm))
                refreshHostedSnapshot()
            },
            onVoiceDragUp: { [weak self] upwardPt in
                guard let self else { return }
                applyReducerEvent(.pillDragVertical(deltaUpPt: upwardPt))
                refreshHostedSnapshot()
            },
            onVoiceTouchUp: { [weak self] in
                guard let self else { return }
                let now = VoxFlowSharedRing.monotonicMillis()
                applyReducerEvent(.pillTouchUp(now: now))
                refreshHostedSnapshot()
            },
            onCancelVoice: { [weak self] in
                guard let self else { return }
                applyReducerEvent(.cancelTapped(now: VoxFlowSharedRing.monotonicMillis()))
                refreshHostedSnapshot()
            },
            onUndoTapped: { [weak self] in
                guard let self else { return }
                applyReducerEvent(.undoChipTapped(now: VoxFlowSharedRing.monotonicMillis()))
                refreshHostedSnapshot()
            },
            onCharacterKey: { [weak self] key in
                guard let self else { return }
                lightHaptic.impactOccurred(intensity: 0.65)
                let isSecure = textDocumentProxy.isSecureTextEntry ?? false
                let result = composer.handleCharacterKey(key, isSecureField: isSecure)
                if let marked = result.marked {
                    textDocumentProxy.setMarkedText(
                        marked,
                        selectedRange: NSRange(location: marked.utf16.count, length: 0)
                    )
                } else if let insert = result.insert {
                    textDocumentProxy.insertText(insert)
                }
                refreshHostedSnapshot()
            },
            onCandidateSelected: { [weak self] index in
                guard let self else { return }
                selectionHaptic.selectionChanged()
                if let committed = composer.selectCandidate(at: index) {
                    textDocumentProxy.unmarkText()
                    textDocumentProxy.insertText(committed)
                }
                refreshHostedSnapshot()
            },
            onBackspace: { [weak self] in
                guard let self else { return }
                lightHaptic.impactOccurred(intensity: 0.6)
                let step = composer.handleBackspace()
                if let marked = step.updatedMarked {
                    if marked.isEmpty {
                        textDocumentProxy.unmarkText()
                    } else {
                        textDocumentProxy.setMarkedText(
                            marked,
                            selectedRange: NSRange(location: marked.utf16.count, length: 0)
                        )
                    }
                } else if step.deleteBackwardInDocument {
                    textDocumentProxy.deleteBackward()
                }
                refreshHostedSnapshot()
            },
            onSpace: { [weak self] in
                guard let self else { return }
                lightHaptic.impactOccurred(intensity: 0.65)
                if let firstCandidate = composer.selectCandidate(at: 0) {
                    textDocumentProxy.unmarkText()
                    textDocumentProxy.insertText(firstCandidate)
                } else {
                    textDocumentProxy.insertText(" ")
                }
                refreshHostedSnapshot()
            },
            onReturn: { [weak self] in
                guard let self else { return }
                lightHaptic.impactOccurred(intensity: 0.75)
                switch interactionState {
                case .toggleToTalkCapturing, .handsFreeLocked:
                    applyReducerEvent(.returnKeyTapped(now: VoxFlowSharedRing.monotonicMillis()))
                default:
                    if !composer.pinyinBuffer.isEmpty, let raw = composer.selectCandidate(at: composer.candidates.count - 1) {
                        textDocumentProxy.unmarkText()
                        textDocumentProxy.insertText(raw)
                    } else {
                        textDocumentProxy.insertText("\n")
                    }
                }
                refreshHostedSnapshot()
            },
            onShiftToggle: { [weak self] in
                guard let self else { return }
                selectionHaptic.selectionChanged()
                composer.toggleShift()
                refreshHostedSnapshot()
            },
            onLanguageToggle: { [weak self] in
                guard let self else { return }
                selectionHaptic.selectionChanged()
                textDocumentProxy.unmarkText()
                composer.toggleLanguage()
                refreshHostedSnapshot()
            },
            onPlaneSwitch: { [weak self] plane in
                guard let self else { return }
                selectionHaptic.selectionChanged()
                textDocumentProxy.unmarkText()
                composer.switchPlane(plane)
                refreshHostedSnapshot()
            },
            onNextKeyboard: { [weak self] in
                self?.advanceToNextInputMode()
            }
        )
    }
}
#endif
