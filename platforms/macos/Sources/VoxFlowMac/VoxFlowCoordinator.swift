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

/// Nonisolated FFI callback trampoline forwarding `libvoxflow_ffi` events onto `@MainActor` `VoxFlowCoordinator`.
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
        invokeOnMainActor(defaultValue: false) { coord in
            coord.applyClientSetPreedit(preeditText)
        }
    }

    func onClearPreedit() -> Bool {
        invokeOnMainActor(defaultValue: true) { coord in
            coord.applyClientClearPreedit()
        }
    }

    func onCommitText(_ committedText: String, replaceSelection: Bool) -> Bool {
        invokeOnMainActor(defaultValue: false) { coord in
            coord.applyClientCommitText(committedText, replaceSelection: replaceSelection)
        }
    }

    func onReplaceLastCommit(oldText: String, newText: String) -> Bool {
        invokeOnMainActor(defaultValue: false) { coord in
            coord.applyClientReplaceLastCommit(oldText: oldText, newText: newText)
        }
    }

    func onHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        if Thread.isMainThread {
            let coord = currentCoordinator()
            MainActor.assumeIsolated {
                coord?.applyClientHudUpdate(snapshot)
            }
        } else {
            let coord = currentCoordinator()
            Task { @MainActor in
                coord?.applyClientHudUpdate(snapshot)
            }
        }
    }

    func onClipboardFallback(_ text: String) -> Bool {
        invokeOnMainActor(defaultValue: false) { coord in
            coord.applyClientClipboardFallback(text)
        }
    }

    private func invokeOnMainActor<T: Sendable>(
        defaultValue: T,
        _ block: @MainActor (VoxFlowCoordinator) -> T
    ) -> T {
        let coord = currentCoordinator()
        if Thread.isMainThread {
            return MainActor.assumeIsolated {
                guard let coord else { return defaultValue }
                return block(coord)
            }
        }
        return DispatchQueue.main.sync {
            MainActor.assumeIsolated {
                guard let coord else { return defaultValue }
                return block(coord)
            }
        }
    }
}

/// Single `@MainActor` session owner driving `VoxCoreSession`, `CoreMLANERunner`, `AudioCaptureEngine`, `VoxFlowIMKController`, `GlobalFnTrigger`, and `VoxCapsulePanel`.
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

    private let logger = Logger(subsystem: "com.voxflow.inputmethod.macos", category: "Coordinator")
    private var coreSession: VoxCoreSession?
    private var callbackBridge: MainActorCallbackBridge?
    private weak var activeIMKController: VoxFlowIMKController?
    private var activeCaretScreenRect: CGRect?
    private var activeContextIsSecure: Bool = false
    private var tickTimer: DispatchSourceTimer?
    private var welcomeWindow: NSWindow?

    public init() {
        self.aneRunner = CoreMLANERunner()
        self.audioEngine = AudioCaptureEngine()
        self.axInjector = AXContextInjector()
        self.globalTrigger = GlobalFnTrigger()
        self.lexiconStore = UserLexiconStore()
        self.capsuleStore = VoxCapsuleRenderStore()
        self.capsuleWindowController = VoxCapsuleWindowController(store: capsuleStore)
        self.showWelcomeCard = !UserDefaults.standard.bool(forKey: "com.voxflow.macos.welcomeCompleted")

        let bridge = MainActorCallbackBridge(coordinator: self)
        self.callbackBridge = bridge
        do {
            let session = try VoxCoreSession(aneRunner: aneRunner, clientSink: bridge)
            try? session.setHotwords(lexiconStore.entries)
            self.coreSession = session
        } catch {
            logger.error("Failed initializing VoxCoreSession: \(error.localizedDescription, privacy: .public)")
        }

        wireSubsystems()
        startMonotonicTickTimer()
    }

    public func bootstrapAsync() {
        globalTrigger.start()
        let runner = self.aneRunner
        Task {
            await runner.warmupModels()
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
        guard let session = coreSession else { return }
        if session.stateTag == .idle {
            let ctx = captureCurrentEditorContext()
            activeCaretScreenRect = ctx.caretScreenRect
            activeContextIsSecure = ctx.isSecureField
            do {
                try session.swipeUpLock(at: now, context: ctx)
                syncAudioCaptureWithSessionState()
            } catch {
                logger.error("Failed starting Hands-Free session: \(error.localizedDescription, privacy: .public)")
            }
        } else {
            _ = try? session.cancel(at: now)
            syncAudioCaptureWithSessionState()
        }
    }

    public func handleEscapeKey(at now: MonotonicMillis = .now()) -> Bool {
        guard let session = coreSession else { return false }
        let state = session.stateTag
        guard state == .capturing || state == .polishing || state == .injecting || state == .notice else {
            return false
        }
        try? session.cancel(at: now)
        syncAudioCaptureWithSessionState()
        return true
    }

    public func handleEnterKey(at now: MonotonicMillis = .now()) -> Bool {
        guard let session = coreSession,
              hudSnapshot.state == .capturing,
              hudSnapshot.triggerMode != .pushToTalk
        else {
            return false
        }
        try? session.enterPressed(at: now)
        syncAudioCaptureWithSessionState()
        return true
    }

    public func handleUndoShortcut(at now: MonotonicMillis = .now()) -> Bool {
        guard let session = coreSession,
              session.stateTag == .committedWatch
        else {
            return false
        }
        do {
            try session.undo(at: now)
            return true
        } catch {
            return false
        }
    }

    public func observePostCommitSurroundingEdit(_ editedText: String, at now: MonotonicMillis = .now()) {
        guard !activeContextIsSecure, !AXContextInjector.isSystemSecureInputActive(),
              let session = coreSession
        else {
            return
        }
        try? session.observeSurroundingEdit(editedText: editedText, at: now)
        drainLearnedObservations()
    }

    public func removeLearnedWord(_ canonical: String) {
        lexiconStore.removeEntry(canonical: canonical)
        try? coreSession?.setHotwords(lexiconStore.entries)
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
        if axInjector.tryCommitViaAccessibility(text) {
            return true
        }
        return axInjector.commitViaGuardedPasteboard(text, synthesizeCommandV: true)
    }

    fileprivate func applyClientReplaceLastCommit(oldText: String, newText: String) -> Bool {
        if let imk = activeIMKController, imk.replaceLastCommittedSpan(oldText: oldText, newText: newText) {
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
        syncAudioCaptureWithSessionState()
    }

    fileprivate func applyClientClipboardFallback(_ text: String) -> Bool {
        axInjector.commitViaGuardedPasteboard(text, synthesizeCommandV: false)
    }

    private func wireSubsystems() {
        let sessionRef = self.coreSession
        audioEngine.onPCMFrames = { samples, sampleRate in
            guard let sessionRef else { return }
            samples.withUnsafeBufferPointer { buf in
                if sessionRef.isMicActive {
                    try? sessionRef.pushAudio(
                        samples: buf,
                        sampleRate: SampleRateHz(sampleRate),
                        at: .now()
                    )
                } else {
                    try? sessionRef.feedPrerollPCM(
                        samples: buf,
                        sampleRate: SampleRateHz(sampleRate)
                    )
                }
            }
        }

        audioEngine.onMicDisconnected = { [weak self] in
            guard let self, let session = self.coreSession else { return }
            try? session.micDisconnected(at: .now())
            self.syncAudioCaptureWithSessionState()
        }

        globalTrigger.onTriggerDown = { [weak self] now in
            guard let self, let session = self.coreSession else { return }
            let ctx = self.captureCurrentEditorContext()
            self.activeCaretScreenRect = ctx.caretScreenRect
            self.activeContextIsSecure = ctx.isSecureField
            try? session.triggerDown(at: now, context: ctx)
            self.syncAudioCaptureWithSessionState()
        }

        globalTrigger.onTriggerUp = { [weak self] now in
            guard let self, let session = self.coreSession else { return }
            try? session.triggerUp(at: now)
            self.syncAudioCaptureWithSessionState()
        }

        globalTrigger.onDoubleTap = { [weak self] now in
            guard let self, let session = self.coreSession else { return }
            if session.stateTag == .idle {
                let ctx = self.captureCurrentEditorContext()
                self.activeCaretScreenRect = ctx.caretScreenRect
                self.activeContextIsSecure = ctx.isSecureField
                try? session.triggerDown(at: now, context: ctx)
            }
            try? session.doubleTap(at: now)
            self.syncAudioCaptureWithSessionState()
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

    private func captureCurrentEditorContext() -> EditorContextSnapshot {
        if let imk = activeIMKController {
            let ctx = imk.captureEditorContext()
            if !ctx.appBundleID.isEmpty || ctx.supportsInlinePreedit {
                return ctx
            }
        }
        return axInjector.snapshotFocusedAppContext()
    }

    private func syncAudioCaptureWithSessionState() {
        guard let session = coreSession else { return }
        if session.isMicActive {
            do {
                try audioEngine.startCapture()
            } catch {
                logger.error("Microphone start failed: \(error.localizedDescription, privacy: .public)")
                try? session.micDisconnected(at: .now())
            }
        } else {
            audioEngine.stopCapture()
        }
    }

    private func startMonotonicTickTimer() {
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now() + 0.25, repeating: 0.25)
        timer.setEventHandler { [weak self] in
            MainActor.assumeIsolated {
                guard let self, let session = self.coreSession else { return }
                let now = MonotonicMillis.now()
                if session.stateTag != .idle {
                    try? session.tickTimer(at: now)
                    if self.activeIMKController == nil,
                       session.stateTag == .committedWatch,
                       !self.activeContextIsSecure,
                       let axSlice = self.axInjector.readFocusedValueSlice()
                    {
                        self.observePostCommitSurroundingEdit(axSlice, at: now)
                    }
                    self.drainLearnedObservations()
                }
            }
        }
        timer.resume()
        self.tickTimer = timer
    }

    private func drainLearnedObservations() {
        guard let session = coreSession, session.pendingObservationCount > 0 else { return }
        guard let payloads = try? session.drainObservationsJSON(), !payloads.isEmpty else { return }
        var updated = false
        for payload in payloads {
            if lexiconStore.ingestObservationJSON(payload) {
                updated = true
            }
        }
        if updated {
            try? session.setHotwords(lexiconStore.entries)
        }
    }
}
