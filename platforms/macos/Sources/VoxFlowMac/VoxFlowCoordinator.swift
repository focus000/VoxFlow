import AppKit
import CoreMLANEBridge
import Foundation
import Observation
import RustCoreBridge
import SwiftUI
import os

/// Persistent JSON store for implicit `UserLexicon` vocabulary learned from 15-second post-commit user edits.
@MainActor
public final class UserLexiconStore {
    public private(set) var entries: [UserLexiconEntry] = []
    private let fileURL: URL

    public init(customFileURL: URL? = nil) {
        if let customFileURL {
            self.fileURL = customFileURL
        } else {
            let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
                ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            self.fileURL = base
                .appendingPathComponent("VoxFlow", isDirectory: true)
                .appendingPathComponent("lexicon_v1.json", isDirectory: false)
        }
        loadFromDisk()
    }

    public func loadFromDisk() {
        guard let data = try? Data(contentsOf: fileURL),
              let decoded = try? JSONDecoder().decode([UserLexiconEntry].self, from: data)
        else {
            return
        }
        self.entries = decoded
    }

    public func ingestObservationJSON(_ jsonString: String) -> Bool {
        guard let data = jsonString.data(using: .utf8),
              let dict = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return false
        }

        let candidateTerm = (dict["learned_term"] as? String)
            ?? (dict["canonical"] as? String)
            ?? extractEditedToken(
                committed: (dict["committed_text"] as? String) ?? "",
                observed: (dict["observed_text"] as? String) ?? (dict["edited_text"] as? String) ?? ""
            )

        guard let cleanTerm = candidateTerm?.trimmingCharacters(in: .whitespacesAndNewlines),
              cleanTerm.count >= 2,
              cleanTerm.count <= 64
        else {
            return false
        }

        if let existingIdx = entries.firstIndex(where: { $0.canonical.caseInsensitiveCompare(cleanTerm) == .orderedSame }) {
            entries[existingIdx].canonical = cleanTerm
            entries[existingIdx].observationCount &+= 1
        } else {
            entries.insert(
                UserLexiconEntry(canonical: cleanTerm, aliases: [], boostScore: 3.5, observationCount: 1),
                at: 0
            )
        }
        persistAtomically()
        return true
    }

    public func removeEntry(canonical: String) {
        entries.removeAll { $0.canonical == canonical }
        persistAtomically()
    }

    private func persistAtomically() {
        let dir = fileURL.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        guard let encoded = try? JSONEncoder().encode(entries) else { return }
        try? encoded.write(to: fileURL, options: .atomic)
    }

    private func extractEditedToken(committed: String, observed: String) -> String? {
        let oldTokens = Set(committed.split(whereSeparator: \.isWhitespace).map(String.init))
        let newTokens = observed.split(whereSeparator: \.isWhitespace).map {
            String($0).trimmingCharacters(in: .punctuationCharacters)
        }
        return newTokens.first { !$0.isEmpty && !oldTokens.contains($0) }
    }
}

private final class MainActorCallbackBridge: VoxClientCallbackSink, @unchecked Sendable {
    private let lock = NSLock()
    private weak var coordinator: VoxFlowCoordinator?

    init(coordinator: VoxFlowCoordinator) {
        self.coordinator = coordinator
    }

    private func currentCoordinator() -> VoxFlowCoordinator? {
        lock.lock()
        defer { lock.unlock() }
        return coordinator
    }

    func onSetPreedit(_ preeditText: String) -> Bool {
        dispatchToMainActor { coord in
            _ = coord.applyClientSetPreedit(preeditText)
        }
        return true
    }

    func onClearPreedit() -> Bool {
        dispatchToMainActor { coord in
            _ = coord.applyClientClearPreedit()
        }
        return true
    }

    func onCommitText(_ committedText: String, replaceSelection: Bool) -> Bool {
        dispatchToMainActor { coord in
            _ = coord.applyClientCommitText(committedText, replaceSelection: replaceSelection)
        }
        return true
    }

    func onReplaceLastCommit(oldText: String, newText: String) -> Bool {
        dispatchToMainActor { coord in
            _ = coord.applyClientReplaceLastCommit(oldText: oldText, newText: newText)
        }
        return true
    }

    func onHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        dispatchToMainActor { coord in
            coord.applyClientHudUpdate(snapshot)
        }
    }

    func onClipboardFallback(_ text: String) -> Bool {
        dispatchToMainActor { coord in
            _ = coord.applyClientClipboardFallback(text)
        }
        return true
    }

    private func dispatchToMainActor(
        _ block: @escaping @MainActor @Sendable (VoxFlowCoordinator) -> Void
    ) {
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let coord = self?.currentCoordinator() else { return }
                block(coord)
            }
        }
    }
}

private struct PCMBackpressureGate: Sendable {
    static let maxInFlightChunks = 8
    private let inFlight = OSAllocatedUnfairLock(initialState: 0)

    var currentCount: Int {
        inFlight.withLock { $0 }
    }

    func tryAcquire() -> Bool {
        inFlight.withLock { count in
            guard count < Self.maxInFlightChunks else { return false }
            count += 1
            return true
        }
    }

    func release() {
        inFlight.withLock { count in
            count = max(0, count - 1)
        }
    }
}

private final class TickTimerCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var timer: DispatchSourceTimer?

    func replace(_ newTimer: DispatchSourceTimer?) {
        lock.lock()
        let old = timer
        timer = newTimer
        lock.unlock()
        old?.cancel()
    }
}

/// Single `@MainActor` session owner driving `VoxCoreSession` on a dedicated serial queue alongside `CoreMLANERunner`, `AudioCaptureEngine`, `VoxFlowIMKController`, `GlobalFnTrigger`, and `VoxCapsulePanel`.
@Observable
@MainActor
public final class VoxFlowCoordinator {
    public static let shared = VoxFlowCoordinator()
    public static let openWelcomeNotificationName = Notification.Name("com.voxflow.macos.openWelcome")

    public let aneRunner: CoreMLANERunner
    public let audioEngine: AudioCaptureEngine
    public let axInjector: AXContextInjector
    public let globalTrigger: GlobalFnTrigger
    public let lexiconStore: UserLexiconStore
    public let capsuleStore: VoxCapsuleRenderStore
    public let capsuleWindowController: VoxCapsuleWindowController

    public private(set) var hudSnapshot: HudCapsuleSnapshot = .idle
    public var placementMode: CapsulePlacementMode = .bottomCenter24pt {
        didSet {
            capsuleWindowController.placementMode = placementMode
            capsuleWindowController.apply(snapshot: hudSnapshot, caretScreenRect: activeCaretScreenRect)
        }
    }
    public var showWelcomeCard: Bool
    public var welcomeSandboxText: String = ""

    @ObservationIgnored
    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "Coordinator")
    @ObservationIgnored
    private let sessionQueue = DispatchQueue(
        label: "com.voxflow.session.serial",
        qos: .userInteractive
    )
    @ObservationIgnored
    private let pcmBackpressureGate = PCMBackpressureGate()
    @ObservationIgnored
    private let shadowStateBox = OSAllocatedUnfairLock(initialState: VoxSessionStateTag.idle)
    @ObservationIgnored
    private let timerCleanup = TickTimerCleanupBox()

    @ObservationIgnored
    private var coreSession: VoxCoreSession?
    @ObservationIgnored
    private var callbackBridge: MainActorCallbackBridge?
    @ObservationIgnored
    private weak var activeIMKController: VoxFlowIMKController?
    @ObservationIgnored
    private var activeCaretScreenRect: CGRect?
    @ObservationIgnored
    private var activeContextIsSecure: Bool = false
    @ObservationIgnored
    private var isWantingMic: Bool = false
    @ObservationIgnored
    private var welcomeWindow: NSWindow?

    public convenience init() {
        self.init(
            aneRunner: CoreMLANERunner(),
            enableHardwareAudioCapture: true,
            customLexiconURL: nil
        )
    }

    public init(
        aneRunner: CoreMLANERunner,
        enableHardwareAudioCapture: Bool = true,
        customLexiconURL: URL? = nil
    ) {
        self.aneRunner = aneRunner
        self.audioEngine = AudioCaptureEngine(enableHardwareCapture: enableHardwareAudioCapture)
        self.axInjector = AXContextInjector()
        self.globalTrigger = GlobalFnTrigger()
        self.lexiconStore = UserLexiconStore(customFileURL: customLexiconURL)
        self.capsuleStore = VoxCapsuleRenderStore()
        self.capsuleWindowController = VoxCapsuleWindowController(store: capsuleStore)
        self.showWelcomeCard = !UserDefaults.standard.bool(forKey: "com.voxflow.macos.welcomeCompleted")

        let bridge = MainActorCallbackBridge(coordinator: self)
        self.callbackBridge = bridge
        let initialEntries = self.lexiconStore.entries
        do {
            let session = try VoxCoreSession(aneRunner: aneRunner, clientSink: bridge)
            self.coreSession = session
            enqueueSession { sess in
                try? sess.setHotwords(initialEntries)
            }
        } catch {
            logger.error("Failed initializing VoxCoreSession: \(error.localizedDescription, privacy: .public)")
        }

        wireSubsystems()
        startMonotonicTickTimer()
    }

    deinit {
        timerCleanup.replace(nil)
    }

    /// Current number of PCM chunks queued onto `sessionQueue` (`0...8`).
    public nonisolated var inFlightPCMChunkCount: Int {
        pcmBackpressureGate.currentCount
    }

    /// Latest `VoxSessionStateTag` published by `sessionQueue` without acquiring `VoxCoreSession`'s lock.
    public nonisolated var sessionStateTag: VoxSessionStateTag {
        shadowStateBox.withLock { $0 }
    }

    /// True when `VoxFlow`'s own Welcome / Test Pad window is visible and focused in-process.
    public var isWelcomeSandboxActive: Bool {
        let windowOpen = (welcomeWindow?.isVisible == true) || showWelcomeCard
        return windowOpen && axInjector.isSelfProcessFocused
    }

    public func bootstrapAsync() {
        globalTrigger.start()
        let runner = self.aneRunner
        Task {
            await runner.warmupModels()
        }
    }

    /// Suspends until all currently queued `sessionQueue` operations and their `@MainActor` UI callbacks complete.
    public func drainPendingEvents() async {
        await Self.awaitSessionQueueDrain(queue: sessionQueue)
    }

    nonisolated private static func awaitSessionQueueDrain(queue: DispatchQueue) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            queue.async {
                DispatchQueue.main.async {
                    continuation.resume()
                }
            }
        }
    }

    /// Presents and activates the AppKit `NSWindow` hosting `ZeroConfigWelcomeCardView`.
    @discardableResult
    public func openWelcomeWindow() -> NSWindow {
        showWelcomeCard = true
        let window: NSWindow
        if let existing = welcomeWindow {
            window = existing
        } else {
            let hostingView = NSHostingView(rootView: ZeroConfigWelcomeCardView(coordinator: self))
            let fitting = hostingView.fittingSize
            let contentRect = NSRect(
                x: 0,
                y: 0,
                width: max(460, fitting.width),
                height: max(310, fitting.height)
            )
            let created = NSWindow(
                contentRect: contentRect,
                styleMask: [.titled, .closable, .fullSizeContentView],
                backing: .buffered,
                defer: false
            )
            created.title = "Welcome to VoxFlow"
            created.titleVisibility = .hidden
            created.titlebarAppearsTransparent = true
            created.isMovableByWindowBackground = true
            created.isReleasedWhenClosed = false
            created.contentView = hostingView
            created.center()
            self.welcomeWindow = created
            window = created
        }

        NSApplication.shared.activate(ignoringOtherApps: true)
        if !window.isVisible {
            window.center()
        }
        window.level = .floating
        window.makeKeyAndOrderFront(nil)
        window.orderFrontRegardless()
        Task { @MainActor [weak window] in
            try? await Task.sleep(for: .milliseconds(600))
            window?.level = .normal
        }
        return window
    }

    /// Closes the Welcome / Test Pad window cleanly without terminating the Menu Bar IME engine.
    public func closeWelcomeWindow() {
        showWelcomeCard = false
        welcomeWindow?.orderOut(nil)
    }

    public func completeWelcomeOnboarding() {
        showWelcomeCard = false
        UserDefaults.standard.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
    }

    public func registerActiveIMKController(_ controller: VoxFlowIMKController) {
        self.activeIMKController = controller
    }

    public func unregisterActiveIMKController(_ controller: VoxFlowIMKController) {
        if self.activeIMKController === controller {
            self.activeIMKController = nil
        }
    }

    public func toggleHandsFreeFromMenu() {
        let now = MonotonicMillis.now()
        let shadow = currentShadowState
        if shadow == .idle || shadow == .committedWatch {
            let ctx = captureCurrentEditorContext()
            activeCaretScreenRect = ctx.caretScreenRect
            activeContextIsSecure = ctx.isSecureField
            enqueueSession { session in
                if session.stateTag == .idle || session.stateTag == .committedWatch {
                    try? session.swipeUpLock(at: now, context: ctx)
                } else {
                    try? session.cancel(at: now)
                }
            }
        } else {
            enqueueSession { session in
                try? session.cancel(at: now)
            }
        }
    }

    public func handleEscapeKey(at now: MonotonicMillis = .now()) -> Bool {
        let shadow = currentShadowState
        let hudState = hudSnapshot.state
        let active = shadow == .capturing || shadow == .polishing || shadow == .injecting || shadow == .notice
            || hudState == .capturing || hudState == .polishing || hudState == .injecting || hudState == .notice
            || hudSnapshot.visible
        guard active else {
            return false
        }
        enqueueSession { session in
            try? session.cancel(at: now)
        }
        return true
    }

    public func handleEnterKey(at now: MonotonicMillis = .now()) -> Bool {
        guard hudSnapshot.state == .capturing,
              hudSnapshot.triggerMode != .pushToTalk
        else {
            return false
        }
        enqueueSession { session in
            try? session.enterPressed(at: now)
        }
        return true
    }

    public func handleUndoShortcut(at now: MonotonicMillis = .now()) -> Bool {
        guard currentShadowState == .committedWatch else {
            return false
        }
        enqueueSession { session in
            try? session.undo(at: now)
        }
        return true
    }

    public func observePostCommitSurroundingEdit(_ editedText: String, at now: MonotonicMillis = .now()) {
        guard !activeContextIsSecure, !AXContextInjector.isSystemSecureInputActive() else {
            return
        }
        enqueueSession { [weak self] session in
            try? session.observeSurroundingEdit(editedText: editedText, at: now)
            Self.drainSessionObservationsIfNeeded(session: session, coordinator: self)
        }
    }

    public func removeLearnedWord(_ canonical: String) {
        lexiconStore.removeEntry(canonical: canonical)
        let entries = lexiconStore.entries
        enqueueSession { session in
            try? session.setHotwords(entries)
        }
    }

    fileprivate func applyClientSetPreedit(_ text: String) -> Bool {
        logger.debug("Streaming inline preedit update (text=\(text, privacy: .private))")
        if let imk = activeIMKController, imk.setInlinePreedit(text) {
            return true
        }
        return true
    }

    fileprivate func applyClientClearPreedit() -> Bool {
        if let imk = activeIMKController {
            return imk.clearInlinePreedit()
        }
        return true
    }

    fileprivate func applyClientCommitText(_ text: String, replaceSelection: Bool) -> Bool {
        logger.debug("Committing polished transcript (text=\(text, privacy: .private))")
        if let imk = activeIMKController, imk.commitInlineText(text, replaceSelection: replaceSelection) {
            return true
        }
        if commitIntoWelcomeSandboxIfActive(text, replaceSelection: replaceSelection) {
            return true
        }
        if axInjector.tryCommitViaAccessibility(text) {
            return true
        }
        return axInjector.commitViaGuardedPasteboard(text, synthesizeCommandV: true)
    }

    fileprivate func applyClientReplaceLastCommit(oldText: String, newText: String) -> Bool {
        if let imk = activeIMKController, imk.replaceLastCommittedSpan(oldText: oldText, newText: newText) {
            return true
        }
        if replaceInWelcomeSandboxIfActive(oldText: oldText, newText: newText) {
            return true
        }
        if !newText.isEmpty && axInjector.tryCommitViaAccessibility(newText) {
            return true
        }
        return false
    }

    fileprivate func applyClientHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        self.hudSnapshot = snapshot
        capsuleWindowController.apply(snapshot: snapshot, caretScreenRect: activeCaretScreenRect)
        let shouldCaptureMic = (snapshot.state == .capturing)
        if shouldCaptureMic != isWantingMic {
            isWantingMic = shouldCaptureMic
            if shouldCaptureMic {
                do {
                    try audioEngine.startCapture()
                } catch {
                    isWantingMic = false
                    logger.error("Microphone start failed: \(error.localizedDescription, privacy: .public)")
                    let now = MonotonicMillis.now()
                    enqueueSession { session in
                        try? session.micDisconnected(at: now)
                    }
                }
            } else {
                audioEngine.stopCapture()
            }
        } else if !shouldCaptureMic && audioEngine.isCapturing {
            audioEngine.stopCapture()
        }
    }

    fileprivate func applyClientClipboardFallback(_ text: String) -> Bool {
        if commitIntoWelcomeSandboxIfActive(text, replaceSelection: false) {
            return true
        }
        return axInjector.commitViaGuardedPasteboard(text, synthesizeCommandV: false)
    }

    private var currentShadowState: VoxSessionStateTag {
        shadowStateBox.withLock { $0 }
    }

    private func enqueueSession(_ operation: @escaping @Sendable (VoxCoreSession) -> Void) {
        guard let session = coreSession else { return }
        Self.scheduleSessionOperation(
            queue: sessionQueue,
            session: session,
            shadowBox: shadowStateBox,
            operation: operation
        )
    }

    nonisolated private static func scheduleSessionOperation(
        queue: DispatchQueue,
        session: VoxCoreSession,
        shadowBox: OSAllocatedUnfairLock<VoxSessionStateTag>,
        operation: @escaping @Sendable (VoxCoreSession) -> Void
    ) {
        queue.async {
            operation(session)
            let updated = session.stateTag
            shadowBox.withLock { $0 = updated }
        }
    }

    nonisolated private static func drainSessionObservationsIfNeeded(
        session: VoxCoreSession,
        coordinator: VoxFlowCoordinator?
    ) {
        guard session.pendingObservationCount > 0,
              let payloads = try? session.drainObservationsJSON(),
              !payloads.isEmpty
        else {
            return
        }
        DispatchQueue.main.async { [weak coordinator] in
            MainActor.assumeIsolated {
                coordinator?.ingestDrainedObservations(payloads)
            }
        }
    }

    private func ingestDrainedObservations(_ payloads: [String]) {
        var updated = false
        for payload in payloads {
            if lexiconStore.ingestObservationJSON(payload) {
                updated = true
            }
        }
        if updated {
            let entries = lexiconStore.entries
            enqueueSession { session in
                try? session.setHotwords(entries)
            }
        }
    }

    private func commitIntoWelcomeSandboxIfActive(_ text: String, replaceSelection: Bool) -> Bool {
        guard isWelcomeSandboxActive else { return false }
        if let textView = welcomeWindow?.firstResponder as? NSTextView, textView.isEditable {
            let range = replaceSelection ? textView.selectedRange() : NSRange(location: textView.selectedRange().location, length: 0)
            textView.insertText(text, replacementRange: range)
            welcomeSandboxText = textView.string
        } else if replaceSelection || welcomeSandboxText.isEmpty {
            welcomeSandboxText = text
        } else {
            let needsSpace = !welcomeSandboxText.hasSuffix(" ")
                && !welcomeSandboxText.hasSuffix("\n")
                && !text.hasPrefix(" ")
            welcomeSandboxText += (needsSpace ? " " : "") + text
        }
        if welcomeSandboxText.count >= 12 {
            completeWelcomeOnboarding()
        }
        return true
    }

    private func replaceInWelcomeSandboxIfActive(oldText: String, newText: String) -> Bool {
        guard isWelcomeSandboxActive, !oldText.isEmpty else { return false }
        guard let range = welcomeSandboxText.range(of: oldText, options: .backwards) else {
            return false
        }
        welcomeSandboxText.replaceSubrange(range, with: newText)
        if newText.isEmpty {
            welcomeSandboxText = welcomeSandboxText.trimmingCharacters(in: .whitespaces)
        }
        if let textView = welcomeWindow?.firstResponder as? NSTextView, textView.isEditable {
            textView.string = welcomeSandboxText
        }
        return true
    }

    private func wireSubsystems() {
        audioEngine.onPCMFrames = Self.makePCMFrameCallback(
            session: coreSession,
            queue: sessionQueue,
            gate: pcmBackpressureGate,
            shadowBox: shadowStateBox
        )

        audioEngine.onMicDisconnected = { [weak self] in
            guard let self else { return }
            self.isWantingMic = false
            let now = MonotonicMillis.now()
            self.enqueueSession { session in
                try? session.micDisconnected(at: now)
            }
        }

        globalTrigger.onTriggerDown = { [weak self] now in
            guard let self else { return }
            let ctx = self.captureCurrentEditorContext()
            self.activeCaretScreenRect = ctx.caretScreenRect
            self.activeContextIsSecure = ctx.isSecureField
            self.enqueueSession { session in
                try? session.triggerDown(at: now, context: ctx)
            }
        }

        globalTrigger.onTriggerUp = { [weak self] now in
            guard let self else { return }
            self.enqueueSession { session in
                try? session.triggerUp(at: now)
            }
        }

        globalTrigger.onDoubleTap = { [weak self] now in
            guard let self else { return }
            let shadow = self.currentShadowState
            let capturedCtx: EditorContextSnapshot? = (shadow == .idle || shadow == .committedWatch)
                ? self.captureCurrentEditorContext()
                : nil
            if let ctx = capturedCtx {
                self.activeCaretScreenRect = ctx.caretScreenRect
                self.activeContextIsSecure = ctx.isSecureField
            }
            self.enqueueSession { session in
                if session.stateTag == .idle || session.stateTag == .committedWatch {
                    let ctx = capturedCtx ?? AXContextInjector.makeInProcessSelfContextSnapshot()
                    try? session.triggerDown(at: now, context: ctx)
                }
                try? session.doubleTap(at: now)
            }
        }

        globalTrigger.onEscapePressed = { [weak self] now in
            self?.handleEscapeKey(at: now) ?? false
        }

        globalTrigger.onEnterPressed = { [weak self] now in
            self?.handleEnterKey(at: now) ?? false
        }

        globalTrigger.onUndoShortcutPressed = { [weak self] now in
            self?.handleUndoShortcut(at: now) ?? false
        }
    }

    nonisolated private static func makePCMFrameCallback(
        session: VoxCoreSession?,
        queue: DispatchQueue,
        gate: PCMBackpressureGate,
        shadowBox: OSAllocatedUnfairLock<VoxSessionStateTag>
    ) -> (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void) {
        { samples, sampleRate in
            guard let session, !samples.isEmpty, gate.tryAcquire() else { return }
            let capturedAt = MonotonicMillis.now()
            queue.async {
                defer { gate.release() }
                samples.withUnsafeBufferPointer { buf in
                    if session.isMicActive {
                        try? session.pushAudio(
                            samples: buf,
                            sampleRate: SampleRateHz(sampleRate),
                            at: capturedAt
                        )
                    } else {
                        try? session.feedPrerollPCM(
                            samples: buf,
                            sampleRate: SampleRateHz(sampleRate)
                        )
                    }
                }
                let updated = session.stateTag
                shadowBox.withLock { $0 = updated }
            }
        }
    }

    private func captureCurrentEditorContext() -> EditorContextSnapshot {
        if let imk = activeIMKController {
            let ctx = imk.captureEditorContext()
            if !ctx.appBundleID.isEmpty || ctx.supportsInlinePreedit {
                return ctx
            }
        }
        if isWelcomeSandboxActive {
            return AXContextInjector.makeInProcessSelfContextSnapshot(
                cursorBefore: String(welcomeSandboxText.suffix(256))
            )
        }
        return axInjector.snapshotFocusedAppContext()
    }

    private func startMonotonicTickTimer() {
        guard let sessionRef = coreSession else { return }
        let timer = Self.makeSessionTickTimer(
            queue: sessionQueue,
            sessionRef: sessionRef,
            shadowBox: shadowStateBox,
            coordinator: self
        )
        timerCleanup.replace(timer)
    }

    // Build DispatchSourceHandler from a nonisolated static context so Swift 6 SE-0423 never injects a MainActor runtime trap onto sessionQueue.
    nonisolated private static func makeSessionTickTimer(
        queue: DispatchQueue,
        sessionRef: VoxCoreSession,
        shadowBox: OSAllocatedUnfairLock<VoxSessionStateTag>,
        coordinator: VoxFlowCoordinator
    ) -> DispatchSourceTimer {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 0.25, repeating: 0.25)
        timer.setEventHandler { [weak coordinator] in
            let currentState = sessionRef.stateTag
            guard currentState != .idle else {
                shadowBox.withLock { $0 = .idle }
                return
            }
            let now = MonotonicMillis.now()
            try? sessionRef.tickTimer(at: now)
            drainSessionObservationsIfNeeded(session: sessionRef, coordinator: coordinator)
            let updatedState = sessionRef.stateTag
            shadowBox.withLock { $0 = updatedState }

            if updatedState == .committedWatch {
                DispatchQueue.main.async { [weak coordinator] in
                    MainActor.assumeIsolated {
                        guard let coordinator,
                              coordinator.activeIMKController == nil,
                              !coordinator.activeContextIsSecure,
                              !coordinator.isWelcomeSandboxActive,
                              let axSlice = coordinator.axInjector.readFocusedValueSlice()
                        else {
                            return
                        }
                        coordinator.observePostCommitSurroundingEdit(axSlice, at: .now())
                    }
                }
            }
        }
        timer.resume()
        return timer
    }
}
