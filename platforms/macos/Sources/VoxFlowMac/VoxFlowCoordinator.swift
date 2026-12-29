import AppKit
import CoreMLANEBridge
import CryptoKit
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
        performSyncOnMainActor(defaultValue: false) { coord in
            coord.applyClientCommitText(committedText, replaceSelection: replaceSelection)
        }
    }

    func onReplaceLastCommit(oldText: String, newText: String) -> Bool {
        performSyncOnMainActor(defaultValue: false) { coord in
            coord.applyClientReplaceLastCommit(oldText: oldText, newText: newText)
        }
    }

    func onHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        dispatchToMainActor { coord in
            coord.applyClientHudUpdate(snapshot)
        }
    }

    func onClipboardFallback(_ text: String) -> Bool {
        performSyncOnMainActor(defaultValue: false) { coord in
            coord.applyClientClipboardFallback(text)
        }
    }

    func onRuntimeStatusChanged(_ status: ANERuntimeStatus) {
        dispatchToMainActor { coord in
            coord.applyEngineRuntimeStatus(status)
        }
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

    private func performSyncOnMainActor<T: Sendable>(
        defaultValue: T,
        _ block: @MainActor @Sendable (VoxFlowCoordinator) -> T
    ) -> T {
        if Thread.isMainThread {
            return MainActor.assumeIsolated {
                guard let coord = self.currentCoordinator() else { return defaultValue }
                return block(coord)
            }
        }
        return DispatchQueue.main.sync {
            MainActor.assumeIsolated {
                guard let coord = self.currentCoordinator() else { return defaultValue }
                return block(coord)
            }
        }
    }
}

@MainActor
private final class WelcomeWindowDelegate: NSObject, NSWindowDelegate {
    weak var coordinator: VoxFlowCoordinator?

    init(coordinator: VoxFlowCoordinator) {
        self.coordinator = coordinator
    }

    func windowWillClose(_ notification: Notification) {
        coordinator?.handleWelcomeWindowWillClose()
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
    nonisolated public static let openWelcomeNotificationName = Notification.Name("com.voxflow.macos.openWelcome")
    nonisolated public static let cliCommandNotificationName = Notification.Name("com.voxflow.macos.cliCommand")

    nonisolated private static let modelAutoFetchGuard = OSAllocatedUnfairLock(initialState: false)
    nonisolated private static let requiredModelRelativeFiles: [String] = [
        "silero-vad/silero.ncnn.param",
        "silero-vad/silero.ncnn.bin",
        "sense-voice-int8/model.ncnn.param",
        "sense-voice-int8/model.ncnn.bin",
        "sense-voice-int8/tokens.txt",
        "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.param",
        "streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin",
        "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.param",
        "streaming-zipformer-small/decoder_jit_trace-pnnx.ncnn.bin",
        "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.param",
        "streaming-zipformer-small/joiner_jit_trace-pnnx.ncnn.bin",
        "streaming-zipformer-small/tokens.txt"
    ]

    public let aneRunner: CoreMLANERunner
    public let audioEngine: AudioCaptureEngine
    public let axInjector: AXContextInjector
    public let globalTrigger: GlobalFnTrigger
    public let lexiconStore: UserLexiconStore
    public let capsuleStore: VoxCapsuleRenderStore
    public let capsuleWindowController: VoxCapsuleWindowController
    public let userDefaults: UserDefaults

    public private(set) var hudSnapshot: HudCapsuleSnapshot = .idle
    public private(set) var engineRuntimeStatus: ANERuntimeStatus
    public private(set) var isMicrophoneAuthorized: Bool
    public private(set) var isAccessibilityTrusted: Bool
    public var placementMode: CapsulePlacementMode = .bottomCenter24pt {
        didSet {
            capsuleWindowController.placementMode = placementMode
            capsuleWindowController.apply(snapshot: hudSnapshot, caretScreenRect: activeCaretScreenRect)
        }
    }
    public var triggerShortcut: MacTriggerShortcut {
        didSet {
            guard triggerShortcut != oldValue else { return }
            isRecordingShortcut = false
            globalTrigger.shortcut = triggerShortcut
            triggerShortcut.save(to: userDefaults)
        }
    }
    public var isRecordingShortcut: Bool = false {
        didSet {
            guard isRecordingShortcut != oldValue else { return }
            globalTrigger.isRecordingCustomShortcut = isRecordingShortcut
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
    @ObservationIgnored
    private var welcomeWindowDelegate: WelcomeWindowDelegate?

    public convenience init() {
        self.init(
            aneRunner: CoreMLANERunner(),
            enableHardwareAudioCapture: true,
            customLexiconURL: nil,
            userDefaults: .standard
        )
    }

    public init(
        aneRunner: CoreMLANERunner,
        enableHardwareAudioCapture: Bool = true,
        customLexiconURL: URL? = nil,
        userDefaults: UserDefaults = .standard,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) {
        let initialShortcut = MacTriggerShortcut.load(from: userDefaults, environment: environment)
        let createdAudioEngine = AudioCaptureEngine(
            enableHardwareCapture: enableHardwareAudioCapture,
            environment: environment
        )
        let createdAXInjector = AXContextInjector()
        self.aneRunner = aneRunner
        self.engineRuntimeStatus = aneRunner.runtimeStatus
        self.audioEngine = createdAudioEngine
        self.axInjector = createdAXInjector
        self.isMicrophoneAuthorized = createdAudioEngine.isMicrophoneAuthorized
        self.isAccessibilityTrusted = createdAXInjector.isAccessibilityTrusted
        self.globalTrigger = GlobalFnTrigger(shortcut: initialShortcut)
        self.lexiconStore = UserLexiconStore(customFileURL: customLexiconURL)
        self.capsuleStore = VoxCapsuleRenderStore()
        self.capsuleWindowController = VoxCapsuleWindowController(store: capsuleStore)
        self.userDefaults = userDefaults
        self.triggerShortcut = initialShortcut
        self.showWelcomeCard = !userDefaults.bool(forKey: "com.voxflow.macos.welcomeCompleted")

        let bridge = MainActorCallbackBridge(coordinator: self)
        self.callbackBridge = bridge
        aneRunner.onRuntimeStatusChange = { [weak bridge] updatedStatus in
            bridge?.onRuntimeStatusChanged(updatedStatus)
        }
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

    /// True when `VoxFlow`'s own Welcome / Test Pad window is visible, key, and focused in-process.
    public var isWelcomeSandboxActive: Bool {
        guard axInjector.isSelfProcessFocused else { return false }
        if let window = welcomeWindow {
            return window.isVisible && (window.isKeyWindow || axInjector.simulateSelfPIDFrontmost)
        }
        return showWelcomeCard
    }

    /// Refreshes observable Microphone and Accessibility TCC state for SwiftUI Menu Bar and Welcome views.
    public func refreshPermissionStatus() {
        let mic = audioEngine.isMicrophoneAuthorized
        if isMicrophoneAuthorized != mic {
            isMicrophoneAuthorized = mic
        }
        let ax = axInjector.isAccessibilityTrusted
        if isAccessibilityTrusted != ax {
            isAccessibilityTrusted = ax
        }
    }

    /// Requests Microphone permission or deep-links System Settings -> Microphone from Menu Bar / Welcome actions.
    public func requestMicrophoneAccessFromUI() {
        Task { @MainActor [weak self] in
            guard let self else { return }
            _ = await self.audioEngine.requestOrOpenMicrophoneAccess()
            self.refreshPermissionStatus()
        }
    }

    /// Requests Accessibility auto-paste permission and refreshes observable TCC status once granted.
    public func requestAccessibilityAccessFromUI() {
        axInjector.requestAccessibilityPrompt()
        refreshPermissionStatus()
        Task { @MainActor [weak self] in
            for _ in 0..<10 {
                try? await Task.sleep(for: .seconds(1.5))
                guard let self else { return }
                self.refreshPermissionStatus()
                if self.isAccessibilityTrusted {
                    break
                }
            }
        }
    }

    public func bootstrapAsync() {
        let runner = self.aneRunner
        let log = self.logger
        runner.markWarmupInProgressIfNeeded()
        engineRuntimeStatus = runner.runtimeStatus
        refreshPermissionStatus()
        globalTrigger.start()
        Task { @MainActor [weak self] in
            await runner.warmupModels()
            self?.engineRuntimeStatus = runner.runtimeStatus
        }
        let disableFetch = ProcessInfo.processInfo.environment["VOXFLOW_DISABLE_AUTO_MODEL_FETCH"]?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        if disableFetch.isEmpty || disableFetch == "0" || disableFetch == "false" {
            Self.launchAutoModelFetchIfNeeded(runner: runner, logger: log)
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

    /// Opens the Welcome window directly in one-click custom trigger shortcut recording mode.
    @discardableResult
    public func openWelcomeWindowForShortcutRecording() -> NSWindow {
        let window = openWelcomeWindow()
        isRecordingShortcut = true
        return window
    }

    /// Presents and activates the AppKit `NSWindow` hosting `ZeroConfigWelcomeCardView`.
    @discardableResult
    public func openWelcomeWindow() -> NSWindow {
        refreshPermissionStatus()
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
                width: max(480, fitting.width),
                height: max(360, fitting.height)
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
            let delegate = WelcomeWindowDelegate(coordinator: self)
            created.delegate = delegate
            self.welcomeWindowDelegate = delegate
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
        isRecordingShortcut = false
        showWelcomeCard = false
        welcomeWindow?.orderOut(nil)
    }

    fileprivate func handleWelcomeWindowWillClose() {
        isRecordingShortcut = false
        showWelcomeCard = false
    }

    public func completeWelcomeOnboarding() {
        userDefaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
        if welcomeWindow?.isVisible != true {
            showWelcomeCard = false
        }
    }

    public func registerActiveIMKController(_ controller: VoxFlowIMKController) {
        self.activeIMKController = controller
    }

    public func unregisterActiveIMKController(_ controller: VoxFlowIMKController) {
        if self.activeIMKController === controller {
            self.activeIMKController = nil
        }
    }

    /// Starts continuous `HandsFreeLocked` dictation from the Menu Bar or `--start` CLI command.
    public func startHandsFreeFromMenu() {
        let now = MonotonicMillis.now()
        let shadow = currentShadowState
        guard shadow == .idle || shadow == .committedWatch || shadow == .notice else {
            return
        }
        let ctx = captureCurrentEditorContext()
        activeCaretScreenRect = ctx.caretScreenRect
        activeContextIsSecure = ctx.isSecureField
        enqueueSession { session in
            let tag = session.stateTag
            if tag == .idle || tag == .committedWatch || tag == .notice {
                try? session.swipeUpLock(at: now, context: ctx)
            }
        }
    }

    /// Finalizes, polishes, and commits active dictation from the Menu Bar (`Finish & Paste Dictation (↩)`) or `--stop` CLI command.
    public func finishDictationFromMenu() {
        let now = MonotonicMillis.now()
        let mainHudMode = hudSnapshot.triggerMode
        enqueueSession { session in
            Self.sealActiveCaptureForCommit(session: session, fallbackMode: mainHudMode, at: now)
        }
    }

    /// Discards active dictation without committing (`Cancel Dictation (Esc)` or `--cancel` CLI command).
    public func cancelDictationFromMenu() {
        let now = MonotonicMillis.now()
        enqueueSession { session in
            try? session.cancel(at: now)
        }
    }

    /// Starts `HandsFreeLocked` dictation when idle, or seals and commits active speech when capturing (`--toggle`).
    public func toggleHandsFreeFromMenu() {
        let now = MonotonicMillis.now()
        let shadow = currentShadowState
        if shadow == .capturing || hudSnapshot.state == .capturing {
            finishDictationFromMenu()
            return
        }
        if shadow == .idle || shadow == .committedWatch || shadow == .notice {
            let ctx = captureCurrentEditorContext()
            activeCaretScreenRect = ctx.caretScreenRect
            activeContextIsSecure = ctx.isSecureField
            let mainHudMode = hudSnapshot.triggerMode
            enqueueSession { session in
                let tag = session.stateTag
                if tag == .idle || tag == .committedWatch || tag == .notice {
                    try? session.swipeUpLock(at: now, context: ctx)
                } else if tag == .capturing {
                    Self.sealActiveCaptureForCommit(session: session, fallbackMode: mainHudMode, at: now)
                }
            }
        }
    }

    /// Executes a `com.voxflow.macos.cliCommand` IPC command (`toggle`, `start`, `stop`, `cancel`, `open-welcome`).
    @discardableResult
    public func handleCLICommand(_ rawCommand: String) -> Bool {
        switch rawCommand.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "toggle":
            toggleHandsFreeFromMenu()
            return true
        case "start":
            startHandsFreeFromMenu()
            return true
        case "stop":
            finishDictationFromMenu()
            return true
        case "cancel":
            cancelDictationFromMenu()
            return true
        case "open-welcome":
            _ = openWelcomeWindow()
            return true
        default:
            logger.warning("Ignored unknown CLI command: \(rawCommand, privacy: .public)")
            return false
        }
    }

    nonisolated private static func sealActiveCaptureForCommit(
        session: VoxCoreSession,
        fallbackMode: VoxTriggerModeTag,
        at now: MonotonicMillis
    ) {
        guard session.stateTag == .capturing else { return }
        let liveMode = (try? session.hudSnapshot(at: now).triggerMode) ?? fallbackMode
        if liveMode == .pushToTalk {
            try? session.triggerUp(at: now)
        }
        if session.stateTag == .capturing {
            try? session.enterPressed(at: now)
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
        let isSessionActiveForCancel = (snapshot.state == .capturing || snapshot.state == .polishing || snapshot.state == .injecting)
        globalTrigger.isSessionCancelHotKeyArmed = isSessionActiveForCancel
        let shouldCaptureMic = (snapshot.state == .capturing)
        if shouldCaptureMic != isWantingMic {
            isWantingMic = shouldCaptureMic
            if shouldCaptureMic {
                do {
                    try audioEngine.startCapture()
                } catch AudioCaptureStartError.microphonePermissionDenied {
                    handleMicrophonePermissionDenied()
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

    private func handleMicrophonePermissionDenied() {
        isWantingMic = false
        refreshPermissionStatus()
        logger.warning("Microphone TCC permission denied; cancelling session and opening Microphone privacy settings")
        let now = MonotonicMillis.now()
        enqueueSession { session in
            try? session.cancel(at: now)
        }
        _ = openWelcomeWindow()
        audioEngine.openSystemMicrophonePrivacySettings()
    }

    fileprivate func applyClientClipboardFallback(_ text: String) -> Bool {
        if commitIntoWelcomeSandboxIfActive(text, replaceSelection: false) {
            return true
        }
        return axInjector.commitViaGuardedPasteboard(text, synthesizeCommandV: false)
    }

    fileprivate func applyEngineRuntimeStatus(_ status: ANERuntimeStatus) {
        self.engineRuntimeStatus = status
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
        let activeTextView: NSTextView?
        if let tv = welcomeWindow?.firstResponder as? NSTextView, tv.isEditable {
            activeTextView = tv
        } else {
            activeTextView = nil
        }

        if let textView = activeTextView, textView.string != welcomeSandboxText, !textView.string.isEmpty {
            welcomeSandboxText = textView.string
        }

        let updatedText: String
        let nextCaretUTF16Offset: Int
        if let textView = activeTextView {
            let nsCurrent = welcomeSandboxText as NSString
            let rawSel = textView.selectedRange()
            let safeLoc = (rawSel.location != NSNotFound && rawSel.location >= 0)
                ? min(rawSel.location, nsCurrent.length)
                : nsCurrent.length
            let safeLen = replaceSelection
                ? min(max(0, rawSel.length), nsCurrent.length - safeLoc)
                : 0
            let targetRange = NSRange(location: safeLoc, length: safeLen)
            updatedText = nsCurrent.replacingCharacters(in: targetRange, with: text)
            nextCaretUTF16Offset = safeLoc + (text as NSString).length
        } else if replaceSelection || welcomeSandboxText.isEmpty {
            updatedText = text
            nextCaretUTF16Offset = (updatedText as NSString).length
        } else {
            let needsSpace = !welcomeSandboxText.hasSuffix(" ")
                && !welcomeSandboxText.hasSuffix("\n")
                && !text.hasPrefix(" ")
                && !Self.endsOrStartsWithCJK(prefix: welcomeSandboxText, suffix: text)
            updatedText = welcomeSandboxText + (needsSpace ? " " : "") + text
            nextCaretUTF16Offset = (updatedText as NSString).length
        }

        welcomeSandboxText = updatedText
        if let textView = activeTextView {
            textView.string = welcomeSandboxText
            let clampedCaret = min(nextCaretUTF16Offset, (welcomeSandboxText as NSString).length)
            textView.setSelectedRange(NSRange(location: clampedCaret, length: 0))
        }
        if welcomeSandboxText.count >= 12 {
            completeWelcomeOnboarding()
        }
        return true
    }

    nonisolated private static func endsOrStartsWithCJK(prefix: String, suffix: String) -> Bool {
        func isCJKScalar(_ scalar: Unicode.Scalar) -> Bool {
            let v = scalar.value
            return (0x4E00...0x9FFF).contains(v)
                || (0x3400...0x4DBF).contains(v)
                || (0x3000...0x303F).contains(v)
                || (0xFF00...0xFFEF).contains(v)
        }
        if let last = prefix.unicodeScalars.last, isCJKScalar(last) {
            return true
        }
        if let first = suffix.unicodeScalars.first, isCJKScalar(first) {
            return true
        }
        return false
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
            self.refreshPermissionStatus()
            let now = MonotonicMillis.now()
            self.enqueueSession { session in
                try? session.micDisconnected(at: now)
            }
        }

        audioEngine.onMicrophonePermissionDenied = { [weak self] in
            self?.handleMicrophonePermissionDenied()
        }

        audioEngine.onPermissionStateChanged = { [weak self] in
            self?.refreshPermissionStatus()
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
            let capturedCtx: EditorContextSnapshot? = (shadow == .idle || shadow == .committedWatch || shadow == .notice)
                ? self.captureCurrentEditorContext()
                : nil
            if let ctx = capturedCtx {
                self.activeCaretScreenRect = ctx.caretScreenRect
                self.activeContextIsSecure = ctx.isSecureField
            }
            self.enqueueSession { session in
                let tag = session.stateTag
                if tag == .idle || tag == .committedWatch || tag == .notice {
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

        globalTrigger.onCustomShortcutRecorded = { [weak self] recorded in
            guard let self else { return }
            self.isRecordingShortcut = false
            if let recorded {
                self.triggerShortcut = recorded
            }
        }
    }

    nonisolated private static func isModelDirectoryComplete(_ dir: URL) -> Bool {
        let fm = FileManager.default
        for rel in requiredModelRelativeFiles {
            let fileURL = dir.appendingPathComponent(rel, isDirectory: false)
            guard let attrs = try? fm.attributesOfItem(atPath: fileURL.path),
                  let size = attrs[.size] as? NSNumber,
                  size.int64Value > 0
            else {
                return false
            }
        }
        return true
    }

    /// Returns `true` when a complete CoreML ANE speech bundle is installed on disk.
    nonisolated public static func hasInstalledCoreMLModels() -> Bool {
        var candidates: [URL] = []
        if let envPath = ProcessInfo.processInfo.environment["VOXFLOW_COREML_MODELS_DIR"], !envPath.isEmpty {
            candidates.append(URL(fileURLWithPath: envPath, isDirectory: true))
        }
        if let userAppSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            candidates.append(
                userAppSupport
                    .appendingPathComponent("VoxFlow", isDirectory: true)
                    .appendingPathComponent("CoreMLModels", isDirectory: true)
            )
        }
        candidates.append(URL(fileURLWithPath: "/Library/Application Support/VoxFlow/CoreMLModels", isDirectory: true))
        if let bundled = Bundle.main.resourceURL?.appendingPathComponent("CoreMLModels", isDirectory: true) {
            candidates.append(bundled)
        }
        return candidates.contains(where: CoreMLANERunner.hasCompleteCoreMLBundle(at:))
    }

    /// Returns `true` when a complete multilingual `ncnn` speech bundle is installed on disk.
    nonisolated public static func hasInstalledMultilingualModels() -> Bool {
        var candidates: [URL] = []
        if let envPath = ProcessInfo.processInfo.environment["VOXFLOW_MODELS_DIR"], !envPath.isEmpty {
            candidates.append(URL(fileURLWithPath: envPath, isDirectory: true))
        }
        if let userAppSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            candidates.append(
                userAppSupport
                    .appendingPathComponent("VoxFlow", isDirectory: true)
                    .appendingPathComponent("models", isDirectory: true)
            )
        }
        candidates.append(URL(fileURLWithPath: "/Library/Application Support/VoxFlow/models", isDirectory: true))
        if let bundled = Bundle.main.resourceURL?.appendingPathComponent("models", isDirectory: true) {
            candidates.append(bundled)
        }
        candidates.append(
            URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
                .appendingPathComponent("models", isDirectory: true)
        )
        return candidates.contains(where: isModelDirectoryComplete)
    }

    nonisolated private static func launchAutoModelFetchIfNeeded(
        runner: CoreMLANERunner,
        logger: Logger
    ) {
        #if arch(arm64)
        let needsNcnnOnArm = !CoreMLANERunner.hostHasNeuralEngineComputeDevice || runner.isCoreMLANEUnavailableOnHost
        let needsInitialFetch = !hasInstalledCoreMLModels()
            || (needsNcnnOnArm && !hasInstalledMultilingualModels())
        #else
        let needsInitialFetch = !hasInstalledMultilingualModels()
        #endif
        guard needsInitialFetch else { return }

        let acquired = modelAutoFetchGuard.withLock { inFlight -> Bool in
            guard !inFlight else { return false }
            inFlight = true
            return true
        }
        guard acquired else { return }

        let bundleVersion = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? ""
        let repo = ProcessInfo.processInfo.environment["VOXFLOW_REPO"] ?? "focus000/VoxFlow"

        Task.detached(priority: .utility) {
            defer {
                modelAutoFetchGuard.withLock { $0 = false }
            }
            guard let userSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first else {
                return
            }

            var candidateTags: [String] = []
            let cleanBundleVer = bundleVersion.trimmingCharacters(in: .whitespacesAndNewlines)
            if !cleanBundleVer.isEmpty {
                candidateTags.append(cleanBundleVer.hasPrefix("v") ? cleanBundleVer : "v\(cleanBundleVer)")
            }
            if let latestTag = await resolveLatestReleaseTag(repo: repo),
               !candidateTags.contains(latestTag)
            {
                candidateTags.append(latestTag)
            }

            #if arch(arm64)
            if !hasInstalledCoreMLModels() {
                let coremlTargetDir = userSupport
                    .appendingPathComponent("VoxFlow", isDirectory: true)
                    .appendingPathComponent("CoreMLModels", isDirectory: true)
                for tag in candidateTags {
                    if await downloadAndInstallModelsArchive(
                        repo: repo,
                        tag: tag,
                        assetPrefix: "voxflow-models-coreml-ane",
                        targetDir: coremlTargetDir,
                        nestedSubdirectoryNames: ["coreml-ane", "CoreMLModels"],
                        isComplete: CoreMLANERunner.hasCompleteCoreMLBundle(at:),
                        logger: logger
                    ) {
                        await runner.warmupModels()
                        break
                    }
                }
            }
            guard !CoreMLANERunner.hostHasNeuralEngineComputeDevice || runner.isCoreMLANEUnavailableOnHost,
                  !hasInstalledMultilingualModels()
            else {
                return
            }
            #else
            guard !hasInstalledMultilingualModels() else { return }
            #endif

            let ncnnTargetDir = userSupport
                .appendingPathComponent("VoxFlow", isDirectory: true)
                .appendingPathComponent("models", isDirectory: true)
            for tag in candidateTags {
                if await downloadAndInstallModelsArchive(
                    repo: repo,
                    tag: tag,
                    assetPrefix: "voxflow-models-ncnn",
                    targetDir: ncnnTargetDir,
                    nestedSubdirectoryNames: ["models"],
                    isComplete: isModelDirectoryComplete,
                    logger: logger
                ) {
                    await runner.warmupModels()
                    return
                }
            }
        }
    }

    nonisolated private static func resolveLatestReleaseTag(repo: String) async -> String? {
        guard let apiURL = URL(string: "https://api.github.com/repos/\(repo)/releases/latest") else {
            return nil
        }
        var req = URLRequest(url: apiURL)
        req.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        req.timeoutInterval = 20
        guard let (data, resp) = try? await URLSession.shared.data(for: req),
              let http = resp as? HTTPURLResponse,
              http.statusCode == 200,
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let tag = json["tag_name"] as? String,
              tag.hasPrefix("v")
        else {
            return nil
        }
        return tag
    }

    nonisolated private static func downloadAndInstallModelsArchive(
        repo: String,
        tag: String,
        assetPrefix: String,
        targetDir: URL,
        nestedSubdirectoryNames: [String],
        isComplete: (URL) -> Bool,
        logger: Logger
    ) async -> Bool {
        let assetName = "\(assetPrefix)-\(tag).tar.gz"
        guard let assetURL = URL(string: "https://github.com/\(repo)/releases/download/\(tag)/\(assetName)") else {
            return false
        }
        let fm = FileManager.default
        let tempWork = fm.temporaryDirectory.appendingPathComponent("vf-models-\(UUID().uuidString)", isDirectory: true)
        defer {
            try? fm.removeItem(at: tempWork)
        }

        do {
            try fm.createDirectory(at: tempWork, withIntermediateDirectories: true)
            let (downloadedTmp, response) = try await URLSession.shared.download(from: assetURL)
            guard let http = response as? HTTPURLResponse, http.statusCode == 200 else {
                return false
            }
            let archivePath = tempWork.appendingPathComponent(assetName, isDirectory: false)
            try fm.moveItem(at: downloadedTmp, to: archivePath)

            if let sumsURL = URL(string: "https://github.com/\(repo)/releases/download/\(tag)/SHA256SUMS.txt"),
               let (sumsData, sumsResp) = try? await URLSession.shared.data(from: sumsURL),
               (sumsResp as? HTTPURLResponse)?.statusCode == 200,
               let sumsText = String(data: sumsData, encoding: .utf8),
               let expectedHex = parseExpectedSHA256(sumsText: sumsText, assetName: assetName)
            {
                let actualHex = try computeFileSHA256Hex(url: archivePath)
                guard actualHex.caseInsensitiveCompare(expectedHex) == .orderedSame else {
                    logger.error("Model bundle SHA-256 mismatch for \(assetName, privacy: .public)")
                    return false
                }
            }

            let unpackDir = tempWork.appendingPathComponent("unpacked", isDirectory: true)
            try fm.createDirectory(at: unpackDir, withIntermediateDirectories: true)

            let tarProc = Process()
            tarProc.executableURL = URL(fileURLWithPath: "/usr/bin/tar")
            tarProc.arguments = ["-xzf", archivePath.path, "-C", unpackDir.path]
            try tarProc.run()
            tarProc.waitUntilExit()
            guard tarProc.terminationStatus == 0 else {
                return false
            }

            var resolvedStage = unpackDir
            if !isComplete(resolvedStage) {
                for nestedName in nestedSubdirectoryNames {
                    let candidate = unpackDir.appendingPathComponent(nestedName, isDirectory: true)
                    if isComplete(candidate) {
                        resolvedStage = candidate
                        break
                    }
                }
            }
            guard isComplete(resolvedStage) else {
                return false
            }

            let parentDir = targetDir.deletingLastPathComponent()
            try fm.createDirectory(at: parentDir, withIntermediateDirectories: true)
            let atomicStage = parentDir.appendingPathComponent(".models.tmp.\(UUID().uuidString)", isDirectory: true)
            try fm.moveItem(at: resolvedStage, to: atomicStage)
            if fm.fileExists(atPath: targetDir.path) {
                _ = try fm.replaceItemAt(targetDir, withItemAt: atomicStage)
            } else {
                try fm.moveItem(at: atomicStage, to: targetDir)
            }
            logger.info("Installed local speech models (\(assetPrefix, privacy: .public)) into \(targetDir.path, privacy: .public)")
            return true
        } catch {
            logger.error("Background model fetch failed for \(assetName, privacy: .public): \(error.localizedDescription, privacy: .public)")
            return false
        }
    }

    nonisolated private static func parseExpectedSHA256(sumsText: String, assetName: String) -> String? {
        for rawLine in sumsText.split(whereSeparator: \.isNewline) {
            let parts = rawLine.split(whereSeparator: \.isWhitespace)
            guard parts.count >= 2 else { continue }
            let fileToken = parts[1].hasPrefix("*") ? String(parts[1].dropFirst()) : String(parts[1])
            if fileToken == assetName {
                return String(parts[0])
            }
        }
        return nil
    }

    nonisolated private static func computeFileSHA256Hex(url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer {
            try? handle.close()
        }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 1024 * 1024), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
        let digest = hasher.finalize()
        return digest.map { String(format: "%02x", $0) }.joined()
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
