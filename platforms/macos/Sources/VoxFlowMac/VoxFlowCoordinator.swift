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
    private let pendingHudSnapshot = OSAllocatedUnfairLock<
        (scheduled: Bool, latest: HudCapsuleSnapshot?)
    >(initialState: (false, nil))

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
        evaluateOnMainActorSync(defaultFallback: false) { coord in
            coord.applyClientCommitText(committedText, replaceSelection: replaceSelection)
        }
    }

    func onReplaceLastCommit(oldText: String, newText: String) -> Bool {
        evaluateOnMainActorSync(defaultFallback: false) { coord in
            coord.applyClientReplaceLastCommit(oldText: oldText, newText: newText)
        }
    }

    func onHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        let shouldSchedule = pendingHudSnapshot.withLock { state -> Bool in
            state.latest = snapshot
            if state.scheduled {
                return false
            }
            state.scheduled = true
            return true
        }
        guard shouldSchedule else { return }
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.flushPendingHudOnMainActor()
            }
        }
    }

    func onClipboardFallback(_ text: String) -> Bool {
        evaluateOnMainActorSync(defaultFallback: false) { coord in
            coord.applyClientClipboardFallback(text)
        }
    }

    func onRuntimeStatusChanged(_ status: ANERuntimeStatus) {
        dispatchToMainActor { coord in
            coord.applyEngineRuntimeStatus(status)
        }
    }

    @MainActor
    private func flushPendingHudOnMainActor() {
        while true {
            let next = pendingHudSnapshot.withLock { state -> HudCapsuleSnapshot? in
                if let snap = state.latest {
                    state.latest = nil
                    return snap
                }
                state.scheduled = false
                return nil
            }
            guard let snap = next else { break }
            currentCoordinator()?.applyClientHudUpdate(snap)
        }
    }

    private func evaluateOnMainActorSync(
        defaultFallback: Bool,
        _ block: @MainActor @Sendable (VoxFlowCoordinator) -> Bool
    ) -> Bool {
        if Thread.isMainThread {
            return MainActor.assumeIsolated {
                flushPendingHudOnMainActor()
                guard let coord = currentCoordinator() else { return defaultFallback }
                return block(coord)
            }
        }
        return DispatchQueue.main.sync {
            MainActor.assumeIsolated {
                flushPendingHudOnMainActor()
                guard let coord = currentCoordinator() else { return defaultFallback }
                return block(coord)
            }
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
}

private final class PCMSampleAccumulator: Sendable {
    static let maxBufferedSamples = 480_000
    private let state = OSAllocatedUnfairLock<
        (samples: [Float], sampleRate: UInt32, drainScheduled: Bool)
    >(initialState: ([], 16_000, false))

    var isDrainScheduled: Bool {
        state.withLock { $0.drainScheduled }
    }

    func enqueue(samples newSamples: [Float], sampleRate: UInt32) -> Bool {
        guard !newSamples.isEmpty else { return false }
        return state.withLock { s in
            if s.sampleRate != sampleRate && !s.samples.isEmpty {
                s.samples.removeAll(keepingCapacity: true)
            }
            s.sampleRate = sampleRate
            if s.samples.count + newSamples.count > Self.maxBufferedSamples {
                let overflow = (s.samples.count + newSamples.count) - Self.maxBufferedSamples
                if overflow >= s.samples.count {
                    s.samples.removeAll(keepingCapacity: true)
                } else {
                    s.samples.removeFirst(overflow)
                }
            }
            s.samples.append(contentsOf: newSamples)
            if s.drainScheduled {
                return false
            }
            s.drainScheduled = true
            return true
        }
    }

    func takeNextBatch() -> (samples: [Float], sampleRate: UInt32)? {
        state.withLock { s in
            if s.samples.isEmpty {
                s.drainScheduled = false
                return nil
            }
            let out = s.samples
            let sr = s.sampleRate
            s.samples.removeAll(keepingCapacity: true)
            return (out, sr)
        }
    }
}

private struct BeanRoutingState: Sendable {
    var hostWantsBeanCapture: Bool = false
    var phase: BeanLifecyclePhase = .unpaired
}

@MainActor
private final class WelcomeWindowLifecycleDelegate: NSObject, NSWindowDelegate {
    weak var coordinator: VoxFlowCoordinator?

    init(coordinator: VoxFlowCoordinator) {
        self.coordinator = coordinator
    }

    func windowWillClose(_ notification: Notification) {
        coordinator?.handleWelcomeWindowWillClose()
    }
}

@MainActor
private final class DebugInspectorWindowLifecycleDelegate: NSObject, NSWindowDelegate {
    weak var coordinator: VoxFlowCoordinator?

    init(coordinator: VoxFlowCoordinator) {
        self.coordinator = coordinator
    }

    func windowWillClose(_ notification: Notification) {
        coordinator?.handleDebugInspectorWindowWillClose()
    }
}

private final class TickTimerCleanupBox: @unchecked Sendable {
    private let lock = NSLock()
    private var timer: DispatchSourceTimer?

    var isArmed: Bool {
        lock.lock()
        defer { lock.unlock() }
        return timer != nil
    }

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
    public static let openDebugInspectorNotificationName = Notification.Name("com.voxflow.macos.openDebugInspector")

    /// Semantic release version formatted as `vX.Y.Z` from `CFBundleShortVersionString` (falling back to `"v0.1.14"` in unbundled SPM tests).
    public nonisolated static var appVersionDisplayString: String {
        let raw = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !raw.isEmpty else { return "v0.1.14" }
        return raw.hasPrefix("v") ? raw : "v\(raw)"
    }

    /// Monotonic integer build rank (`MAJOR * 10000 + MINOR * 100 + PATCH`) for version comparison across app bundles.
    public nonisolated static func versionRank(for bundle: Bundle = .main) -> Int {
        if let shortVer = (bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines),
           !shortVer.isEmpty
        {
            let clean = shortVer.hasPrefix("v") ? String(shortVer.dropFirst()) : shortVer
            let core = clean.split(separator: "-").first.map(String.init) ?? clean
            let parts = core.split(separator: ".").compactMap { Int($0) }
            if parts.count >= 2 {
                let maj = parts[0]
                let min = parts[1]
                let pat = parts.count >= 3 ? parts[2] : 0
                return maj * 10_000 + min * 100 + pat
            }
        }
        if let buildStr = (bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines),
           let buildInt = Int(buildStr)
        {
            return buildInt
        }
        return 114
    }

    nonisolated private static let modelAutoFetchGuard = OSAllocatedUnfairLock(initialState: false)
    nonisolated private static let requiredModelRelativeFiles: [String] = [
        "silero-vad/silero.ncnn.param",
        "silero-vad/silero.ncnn.bin",
        "sense-voice-int8/model.ncnn.param",
        "sense-voice-int8/model.ncnn.bin",
        "sense-voice-int8/tokens.txt",
        "qwen3-0.6b-int8/model.json",
        "qwen3-0.6b-int8/vocab.txt",
        "qwen3-0.6b-int8/merges.txt",
        "qwen3-0.6b-int8/qwen3_embed_token.ncnn.param",
        "qwen3-0.6b-int8/qwen3_embed_token.ncnn.bin",
        "qwen3-0.6b-int8/qwen3_proj_out.ncnn.param",
        "qwen3-0.6b-int8/qwen3_decoder.ncnn.param",
        "qwen3-0.6b-int8/qwen3_decoder.ncnn.bin"
    ]

    public let aneRunner: CoreMLANERunner
    public let audioEngine: AudioCaptureEngine
    public let axInjector: AXContextInjector
    public let globalTrigger: GlobalFnTrigger
    public let lexiconStore: UserLexiconStore
    public let capsuleStore: VoxCapsuleRenderStore
    public let capsuleWindowController: VoxCapsuleWindowController
    public let userDefaults: UserDefaults
    public let beanSession: VoxBeanSession?
    public let beanBluetoothClient: AnkerBeanBluetoothClient?
    public let debugCaptureStore: DebugCaptureStore
    public let evalStateDirectory: URL?
    public let evalSetDirectory: URL

    public private(set) var hudSnapshot: HudCapsuleSnapshot = .idle
    public private(set) var beanStatus: BeanDriveSnapshot = .unpaired
    public private(set) var beanDebugStats: BeanDebugStatsSnapshot = .empty
    public private(set) var latestVADProbability: Float = 0.0
    public private(set) var lastObservedContext: EditorContextSnapshot = EditorContextSnapshot()
    public private(set) var isDebugInspectorVisible: Bool = false
    public private(set) var activeCompanionActivationPolicy: NSApplication.ActivationPolicy = .accessory
    public private(set) var engineRuntimeStatus: ANERuntimeStatus
    public private(set) var isMicrophoneAuthorized: Bool
    public private(set) var isAccessibilityTrusted: Bool

    /// Persisted Magpie gateway, selected remote models, and HuggingFace Dataset vault config (`debug_workbench.json`), decoupled from live IME overrides.
    public var evalWorkbenchConfig: VoxDebugWorkbenchConfig = VoxDebugWorkbenchConfig()
    /// Decoupled multi-model ASR selection matrix (`Local Pareto ASR + Magpie Remote ASR`) that never mutates `debugASRModelChoice`.
    public var evalSelectedAsrTargets: [VoxEvalAsrTarget] = []
    /// Decoupled multi-model post-ASR polish matrix (`Bypass / Deterministic FastPolish / Local SLM / Magpie Remote Polish`) that never mutates `debugQwenPolishMode` or `debugQwenBackendChoice`.
    public var evalSelectedPolishTargets: [VoxEvalPolishTarget] = [.deterministicFastPolish]
    /// Target WAV variant (`Conditioned Pipeline WAV` vs `Anker Bean Raw WAV`) evaluated by 1-click multi-model matrix runs.
    public var evalWavVariant: DebugWavVariant = .conditionedPipeline
    /// Active Y-axis metric tab (`100% - MER%`, `Zero-Edit Rate`, or `100% - Verbatim`) on the inline Pareto chart.
    public var evalChartYMetric: VoxChartYMetric = .accuracy
    /// Quick-add model ID draft for Magpie remote ASR or chat polish models.
    public var magpieQuickAddModelID: String = ""
    public private(set) var magpieDiscoveryReport: VoxMagpieDiscoveryReport?
    public private(set) var latestUtteranceEvalReport: VoxUtteranceEvalReport?
    public private(set) var latestCorpusEvalReport: VoxCorpusEvalReport?
    public private(set) var latestParetoChart: VoxParetoBenchmarkChart?
    public private(set) var isDiscoveringMagpie: Bool = false
    public private(set) var isRunningEvalMatrix: Bool = false
    public private(set) var isSavingFeedbackCase: Bool = false
    public private(set) var isUploadingHfCase: Bool = false
    public private(set) var evalStatusBanner: String?
    public private(set) var evalErrorBanner: String?
    public private(set) var feedbackStatusBanner: String?
    public private(set) var feedbackErrorBanner: String?
    public private(set) var lastExportedSvgURL: URL?
    public private(set) var lastExportedHtmlURL: URL?

    /// Runtime ASR recognizer override controlled from the Debug Inspector (`.auto` by default).
    public var debugASRModelChoice: DebugASRModelChoice = .auto {
        didSet {
            guard debugASRModelChoice != oldValue else { return }
            aneRunner.asrModelOverrideRaw = debugASRModelChoice.rawValue
            engineRuntimeStatus = aneRunner.runtimeStatus
            if debugASRModelChoice.requiresBaseNcnnArchive {
                triggerAutoNcnnComparisonFetchIfPermitted()
            }
        }
    }

    /// Runtime Qwen polish policy controlled from the Debug Inspector (`.auto` by default).
    public var debugQwenPolishMode: DebugQwenPolishMode = .auto {
        didSet {
            guard debugQwenPolishMode != oldValue else { return }
            let mode = debugQwenPolishMode
            aneRunner.qwenPolishModeRaw = mode.rawValue
            coreSession?.setQwenPolishMode(mode)
            enqueueSession { session in
                session.setQwenPolishMode(mode)
            }
        }
    }

    /// Boolean projection backing the Debug Inspector `Qwen SLM` toggle (`true` when `.forceOn` or `.auto`; enabling sets `.forceOn` and disabling sets `.offDeterministic`).
    public var isDebugQwenSwitchOn: Bool {
        get {
            debugQwenPolishMode == .forceOn || debugQwenPolishMode == .auto
        }
        set {
            debugQwenPolishMode = newValue ? .forceOn : .offDeterministic
        }
    }

    /// Runtime Qwen backend engine override controlled from the Debug Inspector (`.auto` by default).
    public var debugQwenBackendChoice: DebugQwenBackendChoice = .auto {
        didSet {
            guard debugQwenBackendChoice != oldValue else { return }
            aneRunner.qwenBackendOverrideRaw = debugQwenBackendChoice.rawValue
            if debugQwenBackendChoice.requiresBaseNcnnArchive {
                triggerAutoNcnnComparisonFetchIfPermitted()
            }
        }
    }

    /// True whenever any ASR model, Qwen polish mode, or Qwen engine selector differs from `.auto`.
    public var hasActiveDebugOverrides: Bool {
        debugASRModelChoice != .auto || debugQwenPolishMode != .auto || debugQwenBackendChoice != .auto
    }

    /// Active `DebugQwenPolishMode` reported by the underlying `VoxCoreSession`.
    public var sessionQwenPolishMode: DebugQwenPolishMode {
        coreSession?.qwenPolishMode ?? debugQwenPolishMode
    }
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
    private let pcmAccumulator = PCMSampleAccumulator()
    @ObservationIgnored
    private let shadowStateBox = OSAllocatedUnfairLock(initialState: VoxSessionStateTag.idle)
    @ObservationIgnored
    private let beanRoutingBox = OSAllocatedUnfairLock(initialState: BeanRoutingState())
    @ObservationIgnored
    private let timerCleanup = TickTimerCleanupBox()
    @ObservationIgnored
    private let beanPumpTimerCleanup = TickTimerCleanupBox()
    @ObservationIgnored
    private let debugTelemetryTimerCleanup = TickTimerCleanupBox()
    @ObservationIgnored
    private let launchEnvironment: [String: String]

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
    private var activeUtteranceContext: EditorContextSnapshot = EditorContextSnapshot()
    @ObservationIgnored
    private var activeUtteranceSource: DebugAudioCaptureSource = .localMicrophone
    @ObservationIgnored
    private var isWantingMic: Bool = false
    @ObservationIgnored
    private var welcomeWindow: NSWindow?
    @ObservationIgnored
    private var welcomeWindowDelegate: WelcomeWindowLifecycleDelegate?
    @ObservationIgnored
    private var debugInspectorWindow: NSWindow?
    @ObservationIgnored
    private var debugInspectorWindowDelegate: DebugInspectorWindowLifecycleDelegate?

    public convenience init() {
        self.init(
            aneRunner: CoreMLANERunner(),
            enableHardwareAudioCapture: true,
            enableHardwareBluetooth: true,
            customLexiconURL: nil,
            customBeanStorageDirectory: nil,
            customDebugCaptureDirectory: nil,
            userDefaults: .standard
        )
    }

    public init(
        aneRunner: CoreMLANERunner,
        enableHardwareAudioCapture: Bool = true,
        enableHardwareBluetooth: Bool? = nil,
        customLexiconURL: URL? = nil,
        customBeanStorageDirectory: URL? = nil,
        customDebugCaptureDirectory: URL? = nil,
        userDefaults: UserDefaults = .standard,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) {
        let initialShortcut = MacTriggerShortcut.load(from: userDefaults, environment: environment)
        let resolvedHardwareBLE = enableHardwareBluetooth ?? enableHardwareAudioCapture
        let createdAudioEngine = AudioCaptureEngine(enableHardwareCapture: enableHardwareAudioCapture)
        let createdAXInjector = AXContextInjector()
        self.launchEnvironment = environment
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

        let resolvedDebugDir: URL?
        if let customDebugCaptureDirectory {
            resolvedDebugDir = customDebugCaptureDirectory
        } else if !enableHardwareAudioCapture {
            resolvedDebugDir = FileManager.default.temporaryDirectory
                .appendingPathComponent("voxflow-debug-isolated-\(UUID().uuidString)", isDirectory: true)
        } else {
            resolvedDebugDir = nil
        }
        let createdDebugStore = DebugCaptureStore(storageDirectory: resolvedDebugDir)
        createdDebugStore.refreshModelAvailability(aneRunner: aneRunner)
        self.debugCaptureStore = createdDebugStore

        let resolvedEvalStateDir: URL?
        if let explicitStateEnv = environment["VOXFLOW_STATE_DIR"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !explicitStateEnv.isEmpty
        {
            resolvedEvalStateDir = URL(fileURLWithPath: explicitStateEnv, isDirectory: true)
        } else if resolvedDebugDir != nil {
            resolvedEvalStateDir = createdDebugStore.storageDirectory.deletingLastPathComponent()
        } else {
            resolvedEvalStateDir = nil
        }
        self.evalStateDirectory = resolvedEvalStateDir

        if let explicitEvalEnv = environment["VOXFLOW_EVAL_SET_DIR"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !explicitEvalEnv.isEmpty
        {
            self.evalSetDirectory = URL(fileURLWithPath: explicitEvalEnv, isDirectory: true)
        } else if let resolvedEvalStateDir {
            self.evalSetDirectory = resolvedEvalStateDir.appendingPathComponent("eval-set", isDirectory: true)
        } else {
            let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
                ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            self.evalSetDirectory = appSupport
                .appendingPathComponent("VoxFlow", isDirectory: true)
                .appendingPathComponent("eval-set", isDirectory: true)
        }

        let loadedWorkbench = (try? VoxEvalBridge.loadWorkbenchConfig(stateDirectory: resolvedEvalStateDir))
            ?? VoxDebugWorkbenchConfig()
        self.evalWorkbenchConfig = loadedWorkbench

        var initialAsrs: [VoxEvalAsrTarget] = []
        if createdDebugStore.isCoreMLBundleInstalled || aneRunner.isCoreMLANEActive {
            initialAsrs.append(.local(.coremlSenseVoiceANE))
        }
        if createdDebugStore.ncnnModelState.isReady {
            initialAsrs.append(.local(.ncnnSenseVoiceInt8))
        }
        if initialAsrs.isEmpty {
            initialAsrs.append(.local(.coremlSenseVoiceANE))
        }
        for magpieID in loadedWorkbench.selectedMagpieAsrModels {
            let target = VoxEvalAsrTarget.magpie(modelID: magpieID)
            if !initialAsrs.contains(target) {
                initialAsrs.append(target)
            }
        }
        self.evalSelectedAsrTargets = initialAsrs

        var initialPolishes: [VoxEvalPolishTarget] = [.deterministicFastPolish]
        for magpiePolishID in loadedWorkbench.selectedMagpiePolishModels {
            let target = VoxEvalPolishTarget.magpieChat(modelID: magpiePolishID)
            if !initialPolishes.contains(target) {
                initialPolishes.append(target)
            }
        }
        self.evalSelectedPolishTargets = initialPolishes

        if let restoredRecord = createdDebugStore.selectedRecord {
            self.latestUtteranceEvalReport = restoredRecord.evalMatrixReport
            self.latestParetoChart = restoredRecord.evalParetoChart
        }

        let resolvedBeanDir: URL?
        if let customBeanStorageDirectory {
            resolvedBeanDir = customBeanStorageDirectory
        } else if !resolvedHardwareBLE {
            resolvedBeanDir = FileManager.default.temporaryDirectory
                .appendingPathComponent("voxflow-bean-isolated-\(UUID().uuidString)", isDirectory: true)
        } else {
            resolvedBeanDir = nil
        }

        if let createdBean = try? VoxBeanSession(storageDirectory: resolvedBeanDir) {
            self.beanSession = createdBean
            let client = AnkerBeanBluetoothClient(
                beanSession: createdBean,
                enableHardwareBluetooth: resolvedHardwareBLE
            )
            self.beanBluetoothClient = client
            if let initialSnap = try? createdBean.statusSnapshot() {
                self.beanStatus = initialSnap
                self.beanRoutingBox.withLock { $0.phase = initialSnap.phase }
            }
        } else {
            self.beanSession = nil
            self.beanBluetoothClient = nil
        }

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
        if beanStatus.phase.requiresPeriodicPump || (beanSession?.hasPersistedBeanPairing == true) {
            ensureBeanPumpTimerRunning()
        }
    }

    deinit {
        timerCleanup.replace(nil)
        beanPumpTimerCleanup.replace(nil)
        debugTelemetryTimerCleanup.replace(nil)
    }

    /// True while a coalesced PCM batch drain is queued onto `sessionQueue`.
    public nonisolated var isPCMDrainScheduled: Bool {
        pcmAccumulator.isDrainScheduled
    }

    /// Latest `VoxSessionStateTag` published by `sessionQueue` without acquiring `VoxCoreSession`'s lock.
    public nonisolated var sessionStateTag: VoxSessionStateTag {
        shadowStateBox.withLock { $0 }
    }

    /// True when `VoxFlow`'s own Welcome / Test Pad window is visible and focused in-process.
    public var isWelcomeSandboxActive: Bool {
        if let win = welcomeWindow, win.isVisible && (win.isKeyWindow || win.isMainWindow || axInjector.isSelfProcessFocused) {
            return true
        }
        let windowOpen = (welcomeWindow?.isVisible == true) || showWelcomeCard
        return windowOpen && axInjector.isSelfProcessFocused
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
            if !Self.hasInstalledCoreMLASRModels() && !Self.hasInstalledMultilingualModels() {
                _ = await CoreMLANERunner.requestSpeechRecognitionPermission()
            }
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
        if beanSession?.hasPersistedBeanPairing == true {
            ensureBeanPumpTimerRunning()
            beanBluetoothClient?.activateIfPersistedPairingExists()
        }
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
        for _ in 0..<2 {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                queue.async {
                    DispatchQueue.main.async {
                        continuation.resume()
                    }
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
            created.title = "Welcome to VoxFlow \(Self.appVersionDisplayString)"
            created.titleVisibility = .hidden
            created.titlebarAppearsTransparent = true
            created.isMovableByWindowBackground = true
            created.isReleasedWhenClosed = false
            let delegate = WelcomeWindowLifecycleDelegate(coordinator: self)
            created.delegate = delegate
            self.welcomeWindowDelegate = delegate
            created.contentView = hostingView
            created.center()
            self.welcomeWindow = created
            window = created
        }

        if !window.isVisible {
            window.center()
        }
        window.level = .floating
        window.makeKeyAndOrderFront(nil)
        window.orderFrontRegardless()
        syncCompanionWindowActivationPolicy()
        NSApplication.shared.activate()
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
        syncCompanionWindowActivationPolicy()
    }

    fileprivate func handleWelcomeWindowWillClose() {
        isRecordingShortcut = false
        showWelcomeCard = false
        syncCompanionWindowActivationPolicy()
    }

    /// Presents and activates the AppKit `NSWindow` hosting `DebugInspectorView` without altering `VoxCapsulePanel` `NoFocusSteal` invariants.
    @discardableResult
    public func openDebugInspectorWindow() -> NSWindow {
        refreshPermissionStatus()
        refreshDebugTelemetry()
        isDebugInspectorVisible = true

        let window: NSWindow
        if let existing = debugInspectorWindow {
            window = existing
        } else {
            let hostingView = NSHostingView(rootView: DebugInspectorView(coordinator: self))
            let contentRect = NSRect(x: 0, y: 0, width: 940, height: 740)
            let created = NSWindow(
                contentRect: contentRect,
                styleMask: [.titled, .closable, .miniaturizable, .resizable],
                backing: .buffered,
                defer: false
            )
            created.title = "VoxFlow Debug Inspector \(Self.appVersionDisplayString)"
            created.minSize = NSSize(width: 860, height: 640)
            created.isReleasedWhenClosed = false
            let delegate = DebugInspectorWindowLifecycleDelegate(coordinator: self)
            created.delegate = delegate
            self.debugInspectorWindowDelegate = delegate
            created.contentView = hostingView
            created.center()
            self.debugInspectorWindow = created
            window = created
        }

        if !window.isVisible {
            window.center()
        }
        window.makeKeyAndOrderFront(nil)
        window.orderFrontRegardless()
        syncCompanionWindowActivationPolicy()
        NSApplication.shared.activate()
        startDebugTelemetryRefreshTimerIfNeeded()
        return window
    }

    /// Closes the Debug Inspector window and restores `.accessory` activation policy when no companion window remains visible.
    public func closeDebugInspectorWindow() {
        isDebugInspectorVisible = false
        debugTelemetryTimerCleanup.replace(nil)
        debugCaptureStore.stop()
        debugInspectorWindow?.orderOut(nil)
        syncCompanionWindowActivationPolicy()
    }

    fileprivate func handleDebugInspectorWindowWillClose() {
        isDebugInspectorVisible = false
        debugTelemetryTimerCleanup.replace(nil)
        debugCaptureStore.stop()
        syncCompanionWindowActivationPolicy()
    }

    /// Restores ASR model, Qwen polish mode, and Qwen backend engine overrides to zero-config `.auto`.
    public func resetDebugOverridesToAuto() {
        debugASRModelChoice = .auto
        debugQwenPolishMode = .auto
        debugQwenBackendChoice = .auto
    }

    /// Refreshes live VAD probability, Anker Bean Opus packet counters, model bundle availability, and focused editor context for the Debug Inspector.
    public func refreshDebugTelemetry() {
        latestVADProbability = aneRunner.latestVADProbability
        if let beanSession {
            let stats = beanSession.debugStats()
            if beanDebugStats != stats {
                beanDebugStats = stats
            }
            if let snap = try? beanSession.statusSnapshot(), beanStatus != snap {
                beanStatus = snap
            }
        }
        debugCaptureStore.refreshModelAvailability(aneRunner: aneRunner)
        if hudSnapshot.state == .idle {
            let ctx = captureCurrentEditorContext()
            if lastObservedContext != ctx {
                lastObservedContext = ctx
            }
        }
    }

    /// Launches SHA-256-verified download or retry of base Apple Silicon CoreML ANE SenseVoice & Silero VAD models.
    public func downloadBaseCoreMLModelsFromUI() {
        let store = debugCaptureStore
        let runner = aneRunner
        Task { @MainActor [weak self] in
            _ = await store.downloadAndInstallBaseCoreMLModels(aneRunner: runner)
            self?.engineRuntimeStatus = runner.runtimeStatus
        }
    }

    /// Launches SHA-256-verified download and atomic installation of `voxflow-models-ncnn-v0.1.13.tar.gz` into `~/Library/Application Support/VoxFlow/models`.
    public func downloadNcnnComparisonModelsFromUI() {
        let store = debugCaptureStore
        let runner = aneRunner
        Task { @MainActor in
            _ = await store.downloadAndInstallNcnnComparisonModels(aneRunner: runner)
        }
    }

    /// Launches an on-demand atomic download for any optional ASR or Qwen SLM bundle from the Debug Inspector.
    public func downloadOptionalModelBundleFromUI(_ bundle: DebugDownloadableModelBundle) {
        let store = debugCaptureStore
        let runner = aneRunner
        Task { @MainActor in
            _ = await store.downloadAndInstallOptionalBundle(bundle, aneRunner: runner)
        }
    }

    /// Persists `evalWorkbenchConfig` (`0600` atomic `debug_workbench.json`) including selected Magpie ASR and polish model IDs.
    public func persistEvalWorkbenchConfig() {
        var updated = evalWorkbenchConfig
        updated.selectedMagpieAsrModels = evalSelectedAsrTargets.compactMap { target in
            if case .magpie(let modelID, _) = target {
                return modelID
            }
            return nil
        }
        updated.selectedMagpiePolishModels = evalSelectedPolishTargets.compactMap { target in
            if case .magpieChat(let modelID) = target {
                return modelID
            }
            return nil
        }
        evalWorkbenchConfig = updated
        do {
            try VoxEvalBridge.saveWorkbenchConfig(updated, stateDirectory: evalStateDirectory)
        } catch {
            evalErrorBanner = error.localizedDescription
        }
    }

    /// Updates Magpie OpenAI-compatible gateway connection credentials and persists `debug_workbench.json`.
    public func updateMagpieGateway(baseURL: String, apiKey: String) {
        evalWorkbenchConfig.magpie.baseURL = baseURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? VoxMagpieGatewayConfig.defaultBaseURL
            : baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
        evalWorkbenchConfig.magpie.apiKey = apiKey
        persistEvalWorkbenchConfig()
    }

    /// Updates the optional private HuggingFace Dataset repo override (`<owner>/<repo>` or empty for auto `<hf-user>/voxflow-eval-vault`).
    public func updateHfDatasetRepoOverride(_ repo: String) {
        let trimmed = repo.trimmingCharacters(in: .whitespacesAndNewlines)
        evalWorkbenchConfig.hfDatasetRepo = trimmed.isEmpty ? nil : trimmed
        persistEvalWorkbenchConfig()
    }

    /// Returns `true` when `target` is checked in the decoupled Multi-Model Eval ASR matrix.
    public func isEvalAsrTargetSelected(_ target: VoxEvalAsrTarget) -> Bool {
        evalSelectedAsrTargets.contains(target)
    }

    /// Toggles `target` inside the decoupled Multi-Model Eval ASR matrix without touching `debugASRModelChoice`.
    public func toggleEvalAsrTarget(_ target: VoxEvalAsrTarget) {
        if let idx = evalSelectedAsrTargets.firstIndex(of: target) {
            if evalSelectedAsrTargets.count > 1 {
                evalSelectedAsrTargets.remove(at: idx)
            }
        } else {
            evalSelectedAsrTargets.append(target)
        }
        persistEvalWorkbenchConfig()
    }

    /// Returns `true` when `target` is checked in the decoupled Multi-Model Eval Polish matrix.
    public func isEvalPolishTargetSelected(_ target: VoxEvalPolishTarget) -> Bool {
        evalSelectedPolishTargets.contains(target)
    }

    /// Toggles `target` inside the decoupled Multi-Model Eval Polish matrix without touching `debugQwenPolishMode` or `debugQwenBackendChoice`.
    public func toggleEvalPolishTarget(_ target: VoxEvalPolishTarget) {
        if let idx = evalSelectedPolishTargets.firstIndex(of: target) {
            if evalSelectedPolishTargets.count > 1 {
                evalSelectedPolishTargets.remove(at: idx)
            }
        } else {
            evalSelectedPolishTargets.append(target)
        }
        persistEvalWorkbenchConfig()
    }

    /// Adds and selects a remote Magpie ASR model ID (for example `openai/gpt-4o-transcribe`, `qwen-cn/qwen3-asr-flash`, `google/gemini-2.5-flash`, `volcengine/doubao-seed-asr-2.0`).
    public func addMagpieAsrModel(_ rawModelID: String) {
        let clean = rawModelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        let target = VoxEvalAsrTarget.magpie(modelID: clean)
        if !evalSelectedAsrTargets.contains(target) {
            evalSelectedAsrTargets.append(target)
        }
        if !evalWorkbenchConfig.selectedMagpieAsrModels.contains(clean) {
            evalWorkbenchConfig.selectedMagpieAsrModels.append(clean)
        }
        persistEvalWorkbenchConfig()
    }

    /// Adds and selects a remote Magpie chat polish model ID (for example `openai/gpt-4.1-mini` or `google/gemini-2.5-flash`).
    public func addMagpiePolishModel(_ rawModelID: String) {
        let clean = rawModelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        let target = VoxEvalPolishTarget.magpieChat(modelID: clean)
        if !evalSelectedPolishTargets.contains(target) {
            evalSelectedPolishTargets.append(target)
        }
        if !evalWorkbenchConfig.selectedMagpiePolishModels.contains(clean) {
            evalWorkbenchConfig.selectedMagpiePolishModels.append(clean)
        }
        persistEvalWorkbenchConfig()
    }

    /// All unique Magpie ASR candidate model IDs combining discovered endpoints, saved config, and active selections.
    public var availableMagpieAsrModelIDs: [String] {
        var seen = Set<String>()
        var ordered: [String] = []
        if let disc = magpieDiscoveryReport {
            for entry in disc.allAsrCapableModels where seen.insert(entry.id).inserted {
                ordered.append(entry.id)
            }
        }
        for id in evalWorkbenchConfig.selectedMagpieAsrModels where seen.insert(id).inserted {
            ordered.append(id)
        }
        for target in evalSelectedAsrTargets {
            if case .magpie(let id, _) = target, seen.insert(id).inserted {
                ordered.append(id)
            }
        }
        return ordered
    }

    /// All unique Magpie chat polish candidate model IDs combining discovered `/models`, saved config, and active selections.
    public var availableMagpiePolishModelIDs: [String] {
        var seen = Set<String>()
        var ordered: [String] = []
        if let disc = magpieDiscoveryReport {
            for entry in disc.chatModels where seen.insert(entry.id).inserted {
                ordered.append(entry.id)
            }
        }
        for id in evalWorkbenchConfig.selectedMagpiePolishModels where seen.insert(id).inserted {
            ordered.append(id)
        }
        for target in evalSelectedPolishTargets {
            if case .magpieChat(let id) = target, seen.insert(id).inserted {
                ordered.append(id)
            }
        }
        return ordered
    }

    /// Probes the configured Magpie gateway (`GET /api/hello`, `/models?kind=transcription`, `/models`) off the main actor.
    @discardableResult
    public func discoverMagpieGatewayModels() async -> VoxMagpieDiscoveryReport? {
        guard !isDiscoveringMagpie else { return nil }
        isDiscoveringMagpie = true
        evalErrorBanner = nil
        persistEvalWorkbenchConfig()
        let gatewayConfig = evalWorkbenchConfig.magpie
        defer { isDiscoveringMagpie = false }

        do {
            let report = try await Task.detached(priority: .userInitiated) {
                try VoxEvalBridge.discoverMagpieModels(config: gatewayConfig)
            }.value
            magpieDiscoveryReport = report
            let gwTitle = [report.gatewayName, report.gatewayVersion]
                .compactMap { $0 }
                .joined(separator: " ")
            evalStatusBanner = "Discovered \(report.allAsrCapableModels.count) ASR + \(report.chatModels.count) chat models\(gwTitle.isEmpty ? "" : " (\(gwTitle))")"
            return report
        } catch {
            evalErrorBanner = error.localizedDescription
            return nil
        }
    }

    /// Runs the decoupled `(ASR x Polish)` evaluation matrix on `recordID` without mutating live IME dictation overrides, setting `audioNeedsConditioning = true` for `.ankerBeanRaw` and `false` for `.conditionedPipeline`.
    @discardableResult
    public func runMultiModelEvalOnRecord(
        _ recordID: UUID,
        wavVariant: DebugWavVariant? = nil
    ) async -> VoxUtteranceEvalReport? {
        guard !isRunningEvalMatrix else { return nil }
        guard let record = debugCaptureStore.records.first(where: { $0.id == recordID }),
              !record.isSecureField
        else {
            return nil
        }

        let requestedVariant = wavVariant ?? evalWavVariant
        let resolvedVariant: DebugWavVariant
        let audioURL: URL
        if requestedVariant == .ankerBeanRaw, let beanURL = record.beanRawWavURL {
            resolvedVariant = .ankerBeanRaw
            audioURL = beanURL
        } else {
            resolvedVariant = .conditionedPipeline
            audioURL = record.pipelineWavURL
        }

        let asrTargets = evalSelectedAsrTargets
        let polishTargets = evalSelectedPolishTargets
        guard !asrTargets.isEmpty, !polishTargets.isEmpty else {
            evalErrorBanner = "Select at least 1 ASR model and 1 polish target."
            return nil
        }

        let needsConditioning = (resolvedVariant == .ankerBeanRaw)
        let expectedTrimmed = record.expectedTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
        let request = VoxUtteranceEvalRequest(
            clipID: "utt-\(record.sessionID)",
            samples16k: [],
            audioPath: audioURL.path,
            audioNeedsConditioning: needsConditioning,
            asrTargets: asrTargets,
            polishTargets: polishTargets,
            contextProfile: VoxEvalContextProfile(
                tag: record.contextProfile,
                languageHint: record.languageHint,
                selectedText: record.selectedText.isEmpty ? nil : record.selectedText
            ),
            locale: record.localeIdentifier,
            selectedText: record.selectedText.isEmpty ? nil : record.selectedText,
            hotwords: lexiconStore.entries.map(\.canonical),
            expectedTranscript: expectedTrimmed.isEmpty ? nil : expectedTrimmed,
            verbatimReference: nil,
            magpieConfig: evalWorkbenchConfig.magpie,
            modelsDir: aneRunner.ncnnModelsDirectory?.path,
            coremlDir: aneRunner.modelDirectory.path
        )

        isRunningEvalMatrix = true
        evalErrorBanner = nil
        let runner = aneRunner
        defer { isRunningEvalMatrix = false }

        do {
            let report = try await Task.detached(priority: .userInitiated) {
                try VoxEvalBridge.runUtteranceMatrix(request, aneRunner: runner)
            }.value
            let chart = VoxParetoBenchmarkChart.fromUtteranceReport(report)
            debugCaptureStore.setEvalMatrixResult(report: report, chart: chart, forRecordID: recordID)
            latestUtteranceEvalReport = report
            latestParetoChart = chart
            evalStatusBanner = "Evaluated \(report.cells.count) pipeline cells (\(asrTargets.count) ASR x \(polishTargets.count) Polish) on \(resolvedVariant.rawValue)"
            return report
        } catch {
            evalErrorBanner = error.localizedDescription
            return nil
        }
    }

    /// Evaluates a saved multi-clip corpus (`<evalSetDirectory>/user_cases` or `models/eval-corpus`) across all selected `(ASR x Polish)` models and updates `latestParetoChart`.
    @discardableResult
    public func runMultiModelEvalOnSavedEvalSet(
        corpusDirectory: URL? = nil,
        maxClips: Int? = nil
    ) async -> VoxCorpusEvalReport? {
        guard !isRunningEvalMatrix else { return nil }
        let fm = FileManager.default
        let resolvedCorpusDir: URL
        if let corpusDirectory {
            resolvedCorpusDir = corpusDirectory
        } else {
            let userCasesDir = evalSetDirectory.appendingPathComponent("user_cases", isDirectory: true)
            let repoCorpusDir = aneRunner.ncnnModelsDirectory?.appendingPathComponent("eval-corpus", isDirectory: true)
            if fm.fileExists(atPath: userCasesDir.appendingPathComponent("manifest.jsonl").path) {
                resolvedCorpusDir = userCasesDir
            } else if let repoCorpusDir,
                      fm.fileExists(atPath: repoCorpusDir.appendingPathComponent("manifest.jsonl").path)
            {
                resolvedCorpusDir = repoCorpusDir
            } else {
                evalErrorBanner = "No saved eval set found yet. Save at least 1 utterance via 'Save to Local Eval Set' first."
                return nil
            }
        }

        let asrTargets = evalSelectedAsrTargets
        let polishTargets = evalSelectedPolishTargets
        guard !asrTargets.isEmpty, !polishTargets.isEmpty else {
            evalErrorBanner = "Select at least 1 ASR model and 1 polish target."
            return nil
        }

        let request = VoxCorpusEvalRequest(
            corpusDir: resolvedCorpusDir.path,
            maxClips: maxClips,
            asrTargets: asrTargets,
            polishTargets: polishTargets,
            magpieConfig: evalWorkbenchConfig.magpie,
            modelsDir: aneRunner.ncnnModelsDirectory?.path,
            coremlDir: aneRunner.modelDirectory.path
        )

        isRunningEvalMatrix = true
        evalErrorBanner = nil
        let runner = aneRunner
        defer { isRunningEvalMatrix = false }

        do {
            let report = try await Task.detached(priority: .userInitiated) {
                try VoxEvalBridge.runCorpusMatrix(request, aneRunner: runner)
            }.value
            latestCorpusEvalReport = report
            latestParetoChart = report.chart
            evalStatusBanner = "Completed \(report.clipCount)-clip corpus matrix across \(report.pipelines.count) pipelines"
            return report
        } catch {
            evalErrorBanner = error.localizedDescription
            return nil
        }
    }

    /// Exports standalone `benchmark-pareto.svg` and interactive `benchmark-pareto.html` via `vf_eval_render_pareto_chart`, optionally opening the HTML report.
    @discardableResult
    public func exportParetoChartArtifacts(
        for chart: VoxParetoBenchmarkChart? = nil,
        outputDirectory: URL? = nil,
        openHTMLInBrowser: Bool = false
    ) throws -> (svgURL: URL, htmlURL: URL) {
        guard let targetChart = chart ?? latestParetoChart ?? debugCaptureStore.selectedRecord?.evalParetoChart else {
            throw VoxCoreFFIError(
                rawCode: VoxFFIStatus.invalidValue.rawValue,
                detail: "No Pareto benchmark chart available to export"
            )
        }
        let svgContent = try VoxEvalBridge.renderParetoChart(
            targetChart,
            metric: evalChartYMetric,
            asInteractiveHTML: false
        )
        let htmlContent = try VoxEvalBridge.renderParetoChart(
            targetChart,
            metric: evalChartYMetric,
            asInteractiveHTML: true
        )

        let outDir = outputDirectory ?? debugCaptureStore.storageDirectory
        try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)
        let svgURL = outDir.appendingPathComponent("benchmark-pareto.svg", isDirectory: false)
        let htmlURL = outDir.appendingPathComponent("benchmark-pareto.html", isDirectory: false)

        try Data(svgContent.utf8).write(to: svgURL, options: .atomic)
        try Data(htmlContent.utf8).write(to: htmlURL, options: .atomic)

        lastExportedSvgURL = svgURL
        lastExportedHtmlURL = htmlURL
        evalStatusBanner = "Saved \(svgURL.lastPathComponent) and \(htmlURL.lastPathComponent)"
        if openHTMLInBrowser {
            NSWorkspace.shared.open(htmlURL)
        }
        return (svgURL, htmlURL)
    }

    /// Updates editable ground-truth `expectedTranscript` on `recordID`, recomputing live `100% - MER%`, `CER`, `WER`, `Zero-Edit`, and any matrix cells in `< 0.5 ms`.
    public func updateExpectedTranscript(
        for recordID: UUID,
        expectedTranscript: String
    ) {
        guard let record = debugCaptureStore.records.first(where: { $0.id == recordID }),
              !record.isSecureField
        else {
            return
        }
        let trimmedExpected = expectedTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
        let liveScore: VoxUtteranceEvalMetrics?
        if trimmedExpected.isEmpty {
            liveScore = nil
        } else {
            liveScore = try? VoxEvalBridge.scoreText(
                VoxScoreTextRequest(
                    hypothesis: record.polishedTranscript.isEmpty ? record.rawTranscript : record.polishedTranscript,
                    expectedRef: trimmedExpected,
                    rawTranscript: record.rawTranscript
                )
            )
        }

        var updatedReport = record.evalMatrixReport
        var updatedChart = record.evalParetoChart
        if var existingReport = updatedReport {
            existingReport.expectedTranscript = trimmedExpected.isEmpty ? nil : trimmedExpected
            for idx in existingReport.cells.indices {
                if trimmedExpected.isEmpty {
                    existingReport.cells[idx].metrics = nil
                } else {
                    existingReport.cells[idx].metrics = try? VoxEvalBridge.scoreText(
                        VoxScoreTextRequest(
                            hypothesis: existingReport.cells[idx].polishedTranscript,
                            expectedRef: trimmedExpected,
                            rawTranscript: existingReport.cells[idx].rawTranscript
                        )
                    )
                }
            }
            let rebuiltChart = VoxParetoBenchmarkChart.fromUtteranceReport(existingReport)
            updatedReport = existingReport
            updatedChart = rebuiltChart
            if debugCaptureStore.selectedRecord?.id == recordID {
                latestUtteranceEvalReport = existingReport
                latestParetoChart = rebuiltChart
            }
        }

        debugCaptureStore.updateGroundTruth(
            forRecordID: recordID,
            expectedTranscript: expectedTranscript,
            liveMetrics: liveScore,
            updatedMatrixReport: updatedReport,
            updatedChart: updatedChart
        )
    }

    /// True when feedback packaging or HuggingFace upload must be blocked due to `Password Shield` / `isSecureField`.
    public func isFeedbackBlockedBySecureShield(for record: DebugUtteranceRecord? = nil) -> Bool {
        if debugCaptureStore.isPasswordShieldActive
            || activeContextIsSecure
            || hudSnapshot.secureLock
            || lastObservedContext.isSecureField
            || axInjector.simulatedSecureFieldOverride == true
        {
            return true
        }
        if let record, record.isSecureField {
            return true
        }
        return false
    }

    /// Saves a non-secure captured utterance to `<evalSetDirectory>/user_cases/<case_id>/` as lossless `.flac` + redacted `case.json` + `manifest.jsonl`.
    @discardableResult
    public func saveFeedbackCaseForRecord(
        _ recordID: UUID,
        explicitCaseID: String? = nil
    ) async -> VoxSavedEvalCaseReceipt? {
        guard !isSavingFeedbackCase else { return nil }
        guard let record = debugCaptureStore.records.first(where: { $0.id == recordID }) else {
            return nil
        }
        if isFeedbackBlockedBySecureShield(for: record) {
            feedbackErrorBanner = "Blocked by Password Shield: secure field utterances cannot be saved or uploaded."
            return nil
        }

        let trimmedExpected = record.expectedTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedExpected = trimmedExpected.isEmpty
            ? (record.polishedTranscript.isEmpty ? record.rawTranscript : record.polishedTranscript)
            : trimmedExpected
        let parsedTags = record.errorTags.compactMap(VoxFeedbackErrorTag.init(rawValue:))

        let req = VoxSaveEvalCaseRequest(
            evalSetDir: evalSetDirectory.path,
            caseID: explicitCaseID,
            isSecureField: record.isSecureField,
            includeAppContext: record.includeAppContext,
            dspPcm16k: [],
            dspAudioPath: record.pipelineWavURL.path,
            rawMicPcm16k: nil,
            rawMicAudioPath: record.beanRawWavURL?.path,
            rawTranscript: record.rawTranscript,
            polishedOutput: record.polishedTranscript,
            expectedExact: resolvedExpected,
            errorTags: parsedTags,
            notes: record.feedbackNotes,
            lang: record.localeIdentifier,
            contextProfile: VoxEvalContextProfile(
                tag: record.contextProfile,
                languageHint: record.languageHint,
                selectedText: record.selectedText.isEmpty ? nil : record.selectedText
            ),
            appName: record.appName,
            appID: record.appBundleID,
            windowTitle: record.windowTitle,
            cursorBefore: record.cursorBefore,
            cursorAfter: record.cursorAfter,
            selectedText: record.selectedText.isEmpty ? nil : record.selectedText,
            screenContext: record.screenContext,
            hotwords: lexiconStore.entries.map(\.canonical),
            asrModelID: record.asrBackendUsed,
            slmModelID: record.polishEngineUsed,
            asrLatencyMs: record.asrLatencyMs,
            polishLatencyMs: record.polishLatencyMs
        )

        isSavingFeedbackCase = true
        feedbackErrorBanner = nil
        defer { isSavingFeedbackCase = false }

        do {
            let receipt = try await Task.detached(priority: .userInitiated) {
                try VoxEvalBridge.saveFeedbackCase(req)
            }.value
            debugCaptureStore.setSavedCaseReceipt(receipt, forRecordID: recordID)
            feedbackStatusBanner = "Saved eval case \(receipt.caseID) (\(URL(fileURLWithPath: receipt.dspAudioPath).lastPathComponent))"
            return receipt
        } catch {
            feedbackErrorBanner = error.localizedDescription
            return nil
        }
    }

    /// Uploads a non-secure feedback case to a private HuggingFace Dataset repo via `hf` CLI (`vf_eval_upload_hf_case_json`), saving locally first if needed.
    @discardableResult
    public func uploadFeedbackCaseToHuggingFaceForRecord(
        _ recordID: UUID,
        repoOverride: String? = nil
    ) async -> VoxHfUploadReceipt? {
        guard !isUploadingHfCase else { return nil }
        guard let initialRecord = debugCaptureStore.records.first(where: { $0.id == recordID }) else {
            return nil
        }
        if isFeedbackBlockedBySecureShield(for: initialRecord) {
            feedbackErrorBanner = "Blocked by Password Shield: secure field utterances cannot be uploaded."
            return nil
        }

        var targetCaseDirPath = initialRecord.savedCaseDir
        if targetCaseDirPath == nil || !FileManager.default.fileExists(atPath: targetCaseDirPath!) {
            guard let saved = await saveFeedbackCaseForRecord(recordID) else {
                return nil
            }
            targetCaseDirPath = saved.caseDir
        }
        guard let validCaseDir = targetCaseDirPath else {
            return nil
        }

        let resolvedRepo = repoOverride ?? evalWorkbenchConfig.hfDatasetRepo
        isUploadingHfCase = true
        feedbackErrorBanner = nil
        defer { isUploadingHfCase = false }

        do {
            let caseURL = URL(fileURLWithPath: validCaseDir, isDirectory: true)
            let receipt = try await Task.detached(priority: .userInitiated) {
                try VoxEvalBridge.uploadFeedbackCaseToHuggingFace(
                    caseDirectory: caseURL,
                    repoOverride: resolvedRepo
                )
            }.value
            debugCaptureStore.setHfUploadReceipt(receipt, forRecordID: recordID)
            feedbackStatusBanner = "Uploaded \(receipt.caseID) to private dataset \(receipt.repoID)"
            return receipt
        } catch {
            feedbackErrorBanner = error.localizedDescription
            return nil
        }
    }

    /// Re-runs any saved Anker Bean Raw WAV or Conditioned Pipeline WAV under the currently selected ASR model and Qwen SLM settings, appending a `DebugABComparisonRun`.
    @discardableResult
    public func reprocessDebugRecord(
        _ recordID: UUID,
        wavVariant: DebugWavVariant = .conditionedPipeline
    ) async -> DebugABComparisonRun? {
        guard let record = debugCaptureStore.records.first(where: { $0.id == recordID }) else {
            return nil
        }
        let targetURL: URL
        switch wavVariant {
        case .ankerBeanRaw:
            guard let rawURL = record.beanRawWavURL else { return nil }
            targetURL = rawURL
        case .conditionedPipeline:
            targetURL = record.pipelineWavURL
        }

        let asrChoice = debugASRModelChoice
        let qwenMode = debugQwenPolishMode
        let qwenBackend = debugQwenBackendChoice
        let profileTag = record.contextProfile.rawValue
        let selectedText = record.selectedText
        let runner = aneRunner

        debugCaptureStore.setReevaluatingRecord(true)
        defer {
            debugCaptureStore.setReevaluatingRecord(false)
        }

        let samples: [Float]
        do {
            samples = try DebugCaptureStore.readPCM16Mono16kWAV(from: targetURL)
        } catch {
            return nil
        }

        let evaluation = await Task.detached(priority: .userInitiated) {
            runner.evaluateSamplesForDebug(
                samples16k: samples,
                asrModelRaw: asrChoice.rawValue,
                qwenModeRaw: qwenMode.rawValue,
                qwenBackendRaw: qwenBackend.rawValue,
                profileTag: profileTag,
                selectedText: selectedText
            )
        }.value

        let comparison = DebugABComparisonRun(
            wavVariant: wavVariant,
            asrModel: asrChoice,
            qwenMode: qwenMode,
            qwenBackend: qwenBackend,
            rawTranscript: evaluation.rawTranscript,
            deterministicText: evaluation.deterministicText,
            finalText: evaluation.finalText,
            asrBackendUsed: evaluation.asrBackendUsed,
            polishEngineUsed: evaluation.polishEngineUsed,
            asrLatencyMs: evaluation.asrLatencyMs,
            polishLatencyMs: evaluation.polishLatencyMs
        )
        debugCaptureStore.appendComparisonRun(comparison, toRecordID: recordID)
        return comparison
    }

    public func completeWelcomeOnboarding() {
        if !userDefaults.bool(forKey: "com.voxflow.macos.welcomeCompleted") {
            userDefaults.set(true, forKey: "com.voxflow.macos.welcomeCompleted")
        }
        if welcomeWindow == nil {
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

    public func toggleHandsFreeFromMenu() {
        let now = MonotonicMillis.now()
        let shadow = currentShadowState
        if shadow == .idle || shadow == .committedWatch {
            beginHardwareCaptureImmediateIfAuthorized()
            let ctx = captureCurrentEditorContext()
            prepareUtteranceCaptureContext(ctx)
            enqueueSession { session in
                if session.stateTag == .idle || session.stateTag == .committedWatch {
                    try? session.swipeUpLock(at: now, context: ctx)
                } else {
                    try? session.cancel(at: now)
                }
            }
        } else {
            aneRunner.clearSealedDebugUtterance()
            beanSession?.clearRawUtterance()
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
        aneRunner.clearSealedDebugUtterance()
        beanSession?.clearRawUtterance()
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

    /// Starts an 8-second one-click BLE pairing scan for the Anker Recording Bean (`D3200`).
    public func pairAnkerBeanFromUI(at now: MonotonicMillis = .now()) {
        guard let beanSession else { return }
        ensureBeanPumpTimerRunning()
        if let beanBluetoothClient {
            beanBluetoothClient.pairOneClick(at: now)
        } else {
            try? beanSession.pairOneClick(at: now)
        }
        if let snap = try? beanSession.statusSnapshot() {
            beanStatus = snap
            beanRoutingBox.withLock { $0.phase = snap.phase }
        }
        pumpBeanSessionNow(at: now)
    }

    /// Unpairs the stored Anker Recording Bean (`D3200`), removes `bean_pairing_v1.json`, and disconnects BLE.
    public func unpairAnkerBeanFromUI(at now: MonotonicMillis = .now()) {
        guard let beanSession else { return }
        if let beanBluetoothClient {
            beanBluetoothClient.unpair(at: now)
        } else {
            try? beanSession.unpair(at: now)
        }
        beanRoutingBox.withLock { state in
            state.phase = .unpaired
            state.hostWantsBeanCapture = false
        }
        if let snap = try? beanSession.statusSnapshot() {
            beanStatus = snap
        } else {
            beanStatus = .unpaired
        }
        beanPumpTimerCleanup.replace(nil)
    }

    /// Toggles `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle) for clamshell MacBook operation.
    public func toggleAnkerBeanHotMicFromUI(at now: MonotonicMillis = .now()) {
        guard let beanSession else { return }
        let nextEnabled = !beanStatus.hotMicStandby
        if let beanBluetoothClient {
            beanBluetoothClient.setHotMicStandby(nextEnabled, at: now)
        } else {
            try? beanSession.setHotMicStandby(nextEnabled, at: now)
        }
        ensureBeanPumpTimerRunning()
        pumpBeanSessionNow(at: now)
    }

    /// Imports `d3200-auth.json` or `BeanBindingCredentials` JSON from `NSPasteboard.general` without mutating clipboard state.
    public func importAnkerBeanKeyFromClipboard(at now: MonotonicMillis = .now()) {
        guard let raw = NSPasteboard.general.string(forType: .string)?
            .trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty
        else {
            return
        }
        do {
            if let beanBluetoothClient {
                try beanBluetoothClient.importCredentialsJSON(raw, at: now)
            } else {
                try beanSession?.importCredentialsJSON(raw, at: now)
            }
            ensureBeanPumpTimerRunning()
            pumpBeanSessionNow(at: now)
        } catch {
            logger.error("Rejected Anker Bean binding key JSON: \(error.localizedDescription, privacy: .public)")
        }
    }

    /// Drives a single deterministic `VoxCoreSession.driveBean` step at `now` for integration tests.
    public func pumpAnkerBeanForTesting(at now: MonotonicMillis) {
        pumpBeanSessionNow(at: now)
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
        captureCompletedUtteranceForDebugIfEligible(committedText: text)
        if commitIntoWelcomeSandboxIfActive(text, replaceSelection: replaceSelection) {
            return true
        }
        if let imk = activeIMKController,
           imk.matchesFrontmostApplication(),
           imk.commitInlineText(text, replaceSelection: replaceSelection)
        {
            return true
        }
        if axInjector.tryCommitViaAccessibility(text) {
            return true
        }
        if axInjector.commitViaGuardedPasteboard(text, synthesizeCommandV: true) {
            return true
        }
        if welcomeWindow?.isVisible == true && !axInjector.isAccessibilityTrusted {
            return forceCommitIntoVisibleWelcomeSandbox(text, replaceSelection: replaceSelection)
        }
        return false
    }

    fileprivate func applyClientReplaceLastCommit(oldText: String, newText: String) -> Bool {
        if replaceInWelcomeSandboxIfActive(oldText: oldText, newText: newText) {
            return true
        }
        if let imk = activeIMKController,
           imk.matchesFrontmostApplication(),
           imk.replaceLastCommittedSpan(oldText: oldText, newText: newText)
        {
            return true
        }
        if !newText.isEmpty && axInjector.tryCommitViaAccessibility(newText) {
            return true
        }
        return false
    }

    fileprivate func applyClientHudUpdate(_ snapshot: HudCapsuleSnapshot) {
        self.hudSnapshot = snapshot
        self.latestVADProbability = aneRunner.latestVADProbability
        if snapshot.secureLock {
            debugCaptureStore.applySecureFieldShield(
                isSecureField: true,
                beanSession: beanSession,
                aneRunner: aneRunner
            )
        } else if snapshot.state == .idle && (activeContextIsSecure || debugCaptureStore.isPasswordShieldActive) {
            activeContextIsSecure = false
            debugCaptureStore.applySecureFieldShield(
                isSecureField: false,
                beanSession: beanSession,
                aneRunner: aneRunner
            )
        }
        capsuleWindowController.apply(snapshot: snapshot, caretScreenRect: activeCaretScreenRect)
        let isSessionActiveForCancel = (snapshot.state == .capturing || snapshot.state == .polishing || snapshot.state == .injecting)
        globalTrigger.isSessionCancelHotKeyArmed = isSessionActiveForCancel
        let shouldCaptureMic = (snapshot.state == .capturing)
        let routeToBean = beanRoutingBox.withLock { state -> Bool in
            let ready = state.phase.isReadyForCapture
            state.hostWantsBeanCapture = shouldCaptureMic && ready
            return ready
        }
        if shouldCaptureMic {
            if routeToBean {
                isWantingMic = false
                if audioEngine.isCapturing {
                    audioEngine.stopCapture()
                }
                if beanBluetoothClient?.enableHardwareBluetooth == true {
                    pumpBeanSessionNow()
                }
            } else if !isWantingMic {
                isWantingMic = true
                if !audioEngine.isCapturing {
                    do {
                        try audioEngine.startCapture()
                    } catch let err as NSError {
                        isWantingMic = false
                        logger.error("Microphone start failed: \(err.localizedDescription, privacy: .public)")
                        let now = MonotonicMillis.now()
                        if err.domain == "com.voxflow.audio" && err.code == -6 {
                            enqueueSession { session in
                                try? session.cancel(at: now)
                            }
                            _ = openWelcomeWindow()
                        } else {
                            enqueueSession { session in
                                try? session.micDisconnected(at: now)
                            }
                        }
                    }
                }
            }
        } else {
            if isWantingMic || audioEngine.isCapturing {
                isWantingMic = false
                audioEngine.stopCapture()
            }
            if routeToBean && beanBluetoothClient?.enableHardwareBluetooth == true {
                pumpBeanSessionNow()
            }
        }
    }

    fileprivate func applyClientClipboardFallback(_ text: String) -> Bool {
        captureCompletedUtteranceForDebugIfEligible(committedText: text)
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
        return forceCommitIntoVisibleWelcomeSandbox(text, replaceSelection: replaceSelection)
    }

    private func forceCommitIntoVisibleWelcomeSandbox(_ text: String, replaceSelection: Bool) -> Bool {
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

    private func beginHardwareCaptureImmediateIfAuthorized() {
        guard !beanRoutingBox.withLock({ $0.phase.isReadyForCapture }) else { return }
        guard audioEngine.isHardwareCaptureEnabled, !audioEngine.isCapturing else { return }
        if audioEngine.isMicrophoneAuthorized {
            try? audioEngine.startCapture()
        }
        let disableFetch = ProcessInfo.processInfo.environment["VOXFLOW_DISABLE_AUTO_MODEL_FETCH"]?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        if disableFetch.isEmpty || disableFetch == "0" || disableFetch == "false" {
            Self.launchAutoModelFetchIfNeeded(runner: aneRunner, logger: logger)
        }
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
            accumulator: pcmAccumulator,
            shadowBox: shadowStateBox,
            beanRoutingBox: beanRoutingBox
        )

        if let beanClient = beanBluetoothClient,
           let session = coreSession,
           let beanSession
        {
            let queue = sessionQueue
            let routingBox = beanRoutingBox
            let shadowBox = shadowStateBox
            beanClient.onEvent = { [weak self, weak beanClient] in
                queue.async { [weak self, weak beanClient] in
                    Self.stepBeanPumpOnSessionQueue(
                        session: session,
                        beanSession: beanSession,
                        beanClient: beanClient,
                        routingBox: routingBox,
                        shadowBox: shadowBox,
                        coordinator: self,
                        at: nil
                    )
                }
            }
        }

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
            guard let self else { return }
            self.isWantingMic = false
            self.refreshPermissionStatus()
            let now = MonotonicMillis.now()
            self.enqueueSession { session in
                try? session.cancel(at: now)
            }
            _ = self.openWelcomeWindow()
        }

        audioEngine.onPermissionStateChanged = { [weak self] in
            self?.refreshPermissionStatus()
        }

        globalTrigger.onTriggerDown = { [weak self] now in
            guard let self else { return }
            self.beginHardwareCaptureImmediateIfAuthorized()
            let ctx = self.captureCurrentEditorContext()
            self.prepareUtteranceCaptureContext(ctx)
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
            if shadow == .idle || shadow == .committedWatch {
                self.beginHardwareCaptureImmediateIfAuthorized()
            }
            let capturedCtx: EditorContextSnapshot? = (shadow == .idle || shadow == .committedWatch)
                ? self.captureCurrentEditorContext()
                : nil
            if let ctx = capturedCtx {
                self.prepareUtteranceCaptureContext(ctx)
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

        globalTrigger.onCustomShortcutRecorded = { [weak self] recorded in
            guard let self else { return }
            self.isRecordingShortcut = false
            if let recorded {
                self.triggerShortcut = recorded
            }
        }

        globalTrigger.onDefaultShortcutConflictFallback = { [weak self] fallbackShortcut in
            guard let self else { return }
            if self.userDefaults.data(forKey: MacTriggerShortcut.userDefaultsKey) == nil {
                self.triggerShortcut = fallbackShortcut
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

    nonisolated private static func coreMLCandidateDirectories() -> [URL] {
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
        return candidates
    }

    nonisolated private static func hasInstalledCoreMLASRModels() -> Bool {
        coreMLCandidateDirectories().contains(where: CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at:))
    }

    nonisolated private static func hasInstalledCoreMLModels() -> Bool {
        coreMLCandidateDirectories().contains(where: CoreMLANERunner.hasCompleteCoreMLAndQwenBundle(at:))
    }

    nonisolated private static func hasInstalledMultilingualModels() -> Bool {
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
        let needsInitialFetch = !hasInstalledCoreMLModels()
            || (runner.isCoreMLANEUnavailableOnHost && !hasInstalledMultilingualModels())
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
                var fetchedFullBundle = false
                for tag in candidateTags {
                    if await downloadAndInstallModelsArchive(
                        repo: repo,
                        tag: tag,
                        assetPrefix: "voxflow-models-coreml-ane",
                        targetDir: coremlTargetDir,
                        nestedSubdirectoryNames: ["coreml-ane", "CoreMLModels"],
                        isComplete: CoreMLANERunner.hasCompleteCoreMLAndQwenBundle(at:),
                        logger: logger
                    ) {
                        fetchedFullBundle = true
                        await runner.warmupModels()
                        break
                    }
                }
                if !fetchedFullBundle && !hasInstalledCoreMLASRModels() {
                    if await downloadCoreMLASRFilesFromHuggingFaceMirrors(targetDir: coremlTargetDir, logger: logger) {
                        await runner.warmupModels()
                    }
                }
            }
            guard runner.isCoreMLANEUnavailableOnHost, !hasInstalledMultilingualModels() else {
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

    internal struct CoreMLRemoteFileSpec: Sendable {
        let remoteRepo: String
        let relPath: String
        let minBytes: Int64
        let sha256: String
    }

    nonisolated internal static let coreMLASRRemoteFileSpecs: [CoreMLRemoteFileSpec] = [
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoicePreprocessor.mlmodelc/coremldata.bin",
            minBytes: 200,
            sha256: "e64cc73b2a9b01bad799a23874bc20dba3cf3342c23e3f60012c3e884f682944"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoicePreprocessor.mlmodelc/model.mil",
            minBytes: 10_000,
            sha256: "1b9b18be0a35b11165269b1ca071a30af736deb314d8bd82d9540c769137a70e"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoicePreprocessor.mlmodelc/weights/weight.bin",
            minBytes: 2_500_000,
            sha256: "69c630a115da5e4db36ec41662f0b776c0ef33ec6776d86f8cdaaba022518396"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoicePreprocessor.mlmodelc/analytics/coremldata.bin",
            minBytes: 100,
            sha256: "5bdb0b132e48c7e852ec18eeba7e217b6cb7153e6a939ce76b5ed17242e956dd"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoiceSmall_int8.mlmodelc/coremldata.bin",
            minBytes: 200,
            sha256: "55ef1c194e641418817d7d07f6bfbd8032571e800b81264caba37eb63a95335b"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoiceSmall_int8.mlmodelc/model.mil",
            minBytes: 500_000,
            sha256: "015fe7242a15eeb2fc0ca7f908ca3a09a5826b36e7d7f704803c8bbe60c1a148"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoiceSmall_int8.mlmodelc/weights/weight.bin",
            minBytes: 200_000_000,
            sha256: "dab122c65d5043cba5b47561d5c1d3a049dd123c662e802d9dbce8fdd0505a38"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "SenseVoiceSmall_int8.mlmodelc/analytics/coremldata.bin",
            minBytes: 100,
            sha256: "ab5e9ee0d49e1f88838f1c2178cbe58a20dac12b50c4da803a75a54c6229845a"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/sensevoice-small-coreml/resolve/main",
            relPath: "vocab.json",
            minBytes: 250_000,
            sha256: "a2594fc1474e78973149cba8cd1f603ebed8c39c7decb470631f66e70ce58e97"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/silero-vad-coreml/resolve/main",
            relPath: "silero-vad-unified-256ms-v6.2.1.mlmodelc/coremldata.bin",
            minBytes: 200,
            sha256: "7db35a4fd995222a7fb0129713473b15d1462572ab4a2e5e4d56bcaad9e40f41"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/silero-vad-coreml/resolve/main",
            relPath: "silero-vad-unified-256ms-v6.2.1.mlmodelc/metadata.json",
            minBytes: 500,
            sha256: "2740be542c611e1ba358e1849b4e265c65cdf0b17192767e1e5de86a31ac94d6"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/silero-vad-coreml/resolve/main",
            relPath: "silero-vad-unified-256ms-v6.2.1.mlmodelc/model.mil",
            minBytes: 20_000,
            sha256: "c6a9d1bf22d413265da0a07a1d14151c3ea2fad296b3aa5859275b33ef1c3270"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/silero-vad-coreml/resolve/main",
            relPath: "silero-vad-unified-256ms-v6.2.1.mlmodelc/weights/weight.bin",
            minBytes: 800_000,
            sha256: "53ecc8b5081146140ab654c89109cf001f2183abddd7a2411c5081feeffff063"
        ),
        CoreMLRemoteFileSpec(
            remoteRepo: "FluidInference/silero-vad-coreml/resolve/main",
            relPath: "silero-vad-unified-256ms-v6.2.1.mlmodelc/analytics/coremldata.bin",
            minBytes: 100,
            sha256: "8067594eb3126ab8318af507f0c00cabfed40d5fedb8a0ee5075dd02e903d909"
        )
    ]

    nonisolated internal static func downloadCoreMLASRFilesFromHuggingFaceMirrors(
        targetDir: URL,
        mirrorBases: [String] = ["https://huggingface.co", "https://hf-mirror.com"],
        fileSpecs: [CoreMLRemoteFileSpec] = coreMLASRRemoteFileSpecs,
        requireCompleteBundleCheck: Bool = true,
        logger: Logger
    ) async -> Bool {
        let fm = FileManager.default
        do {
            try fm.createDirectory(at: targetDir, withIntermediateDirectories: true)
            for spec in fileSpecs {
                let expectedDigest = spec.sha256.lowercased()
                let dest = targetDir.appendingPathComponent(spec.relPath, isDirectory: false)
                if let attrs = try? fm.attributesOfItem(atPath: dest.path),
                   let sz = attrs[.size] as? NSNumber,
                   sz.int64Value >= spec.minBytes,
                   (try? computeFileSHA256Hex(url: dest).lowercased()) == expectedDigest
                {
                    continue
                }
                try fm.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
                var downloaded = false
                for base in mirrorBases {
                    guard let url = URL(string: "\(base)/\(spec.remoteRepo)/\(spec.relPath)") else { continue }
                    guard let (tmpURL, resp) = try? await URLSession.shared.download(from: url) else { continue }
                    let httpOK = (resp as? HTTPURLResponse).map { $0.statusCode == 200 } ?? url.isFileURL
                    guard httpOK,
                          let attrs = try? fm.attributesOfItem(atPath: tmpURL.path),
                          let sz = attrs[.size] as? NSNumber,
                          sz.int64Value >= spec.minBytes,
                          let actualDigest = try? computeFileSHA256Hex(url: tmpURL).lowercased(),
                          actualDigest == expectedDigest
                    else {
                        try? fm.removeItem(at: tmpURL)
                        continue
                    }
                    let part = dest.appendingPathExtension("tmp.\(UUID().uuidString)")
                    try? fm.removeItem(at: part)
                    try fm.moveItem(at: tmpURL, to: part)
                    if fm.fileExists(atPath: dest.path) {
                        _ = try fm.replaceItemAt(dest, withItemAt: part)
                    } else {
                        try fm.moveItem(at: part, to: dest)
                    }
                    downloaded = true
                    break
                }
                if !downloaded {
                    logger.warning("Failed fetching verified CoreML ASR file \(spec.relPath, privacy: .public) from mirrors")
                    return false
                }
            }
            return requireCompleteBundleCheck
                ? CoreMLANERunner.hasCompleteSenseVoiceCoreMLBundle(at: targetDir)
                : true
        } catch {
            logger.error("Mirror CoreML ASR fetch error: \(error.localizedDescription, privacy: .public)")
            return false
        }
    }

    nonisolated private static func makePCMFrameCallback(
        session: VoxCoreSession?,
        queue: DispatchQueue,
        accumulator: PCMSampleAccumulator,
        shadowBox: OSAllocatedUnfairLock<VoxSessionStateTag>,
        beanRoutingBox: OSAllocatedUnfairLock<BeanRoutingState>
    ) -> (@Sendable (_ samples: [Float], _ sampleRateHz: UInt32) -> Void) {
        { samples, sampleRate in
            guard let session,
                  !samples.isEmpty,
                  !beanRoutingBox.withLock({ $0.phase.isReadyForCapture }),
                  accumulator.enqueue(samples: samples, sampleRate: sampleRate)
            else {
                return
            }
            queue.async {
                while let batch = accumulator.takeNextBatch() {
                    guard !beanRoutingBox.withLock({ $0.phase.isReadyForCapture }) else { continue }
                    let sliceSize = 1_600
                    var offset = 0
                    while offset < batch.samples.count {
                        let end = min(offset + sliceSize, batch.samples.count)
                        let slice = Array(batch.samples[offset..<end])
                        let now = MonotonicMillis.now()
                        slice.withUnsafeBufferPointer { buf in
                            if session.isMicActive {
                                try? session.pushAudio(
                                    samples: buf,
                                    sampleRate: SampleRateHz(batch.sampleRate),
                                    at: now
                                )
                            } else {
                                try? session.feedPrerollPCM(
                                    samples: buf,
                                    sampleRate: SampleRateHz(batch.sampleRate)
                                )
                            }
                        }
                        offset = end
                    }
                }
                let updated = session.stateTag
                shadowBox.withLock { $0 = updated }
            }
        }
    }

    private func captureCurrentEditorContext() -> EditorContextSnapshot {
        if isWelcomeSandboxActive {
            return AXContextInjector.makeInProcessSelfContextSnapshot(
                cursorBefore: String(welcomeSandboxText.suffix(256)),
                isSecureField: axInjector.simulatedSecureFieldOverride
            )
        }
        if let imk = activeIMKController, imk.matchesFrontmostApplication() {
            var ctx = imk.captureEditorContext()
            if let overrideSecure = axInjector.simulatedSecureFieldOverride {
                ctx.isSecureField = overrideSecure
            }
            if !ctx.appBundleID.isEmpty || ctx.supportsInlinePreedit {
                return ctx
            }
        }
        return axInjector.snapshotFocusedAppContext()
    }

    private func prepareUtteranceCaptureContext(_ ctx: EditorContextSnapshot) {
        activeCaretScreenRect = ctx.caretScreenRect
        activeContextIsSecure = ctx.isSecureField
        activeUtteranceContext = ctx
        lastObservedContext = ctx
        activeUtteranceSource = beanRoutingBox.withLock({ $0.phase.isReadyForCapture })
            ? .ankerBeanBLE
            : .localMicrophone
        debugCaptureStore.applySecureFieldShield(
            isSecureField: ctx.isSecureField,
            beanSession: beanSession,
            aneRunner: aneRunner
        )
    }

    private func captureCompletedUtteranceForDebugIfEligible(committedText: String) {
        if activeContextIsSecure || activeUtteranceContext.isSecureField || hudSnapshot.secureLock {
            debugCaptureStore.applySecureFieldShield(
                isSecureField: true,
                beanSession: beanSession,
                aneRunner: aneRunner
            )
            return
        }
        let sealed = aneRunner.takeSealedDebugUtterance()
        let beanRaw = beanSession?.takeRawUtterancePCM() ?? []
        if let beanSession {
            beanDebugStats = beanSession.debugStats()
        }
        guard sealed != nil || !beanRaw.isEmpty else {
            return
        }
        let resolvedSessionID = hudSnapshot.sessionID.rawValue > 0
            ? hudSnapshot.sessionID.rawValue
            : (coreSession?.currentSessionID.rawValue ?? 0)
        _ = debugCaptureStore.recordUtterance(
            sessionID: resolvedSessionID,
            source: (!beanRaw.isEmpty || activeUtteranceSource == .ankerBeanBLE)
                ? .ankerBeanBLE
                : .localMicrophone,
            context: activeUtteranceContext,
            pipelineSamples16k: sealed?.samples16k ?? [],
            beanRawSamples16k: beanRaw,
            rawTranscript: sealed?.rawTranscript ?? committedText,
            polishedTranscript: committedText,
            qwenOutputText: sealed?.qwenOutputText,
            asrModelChoice: debugASRModelChoice,
            qwenPolishMode: debugQwenPolishMode,
            qwenBackendChoice: debugQwenBackendChoice,
            asrBackendUsed: sealed?.asrBackendUsed ?? debugASRModelChoice.title,
            polishEngineUsed: sealed?.polishEngineUsed ?? debugQwenPolishMode.detailedTitle,
            asrLatencyMs: sealed?.asrLatencyMs ?? 0.0,
            polishLatencyMs: sealed?.polishLatencyMs ?? 0.0,
            beanSession: beanSession,
            aneRunner: aneRunner
        )
    }

    private func syncCompanionWindowActivationPolicy() {
        let welcomeOpen = (welcomeWindow?.isVisible == true) || showWelcomeCard
        let debugOpen = (debugInspectorWindow?.isVisible == true) || isDebugInspectorVisible
        let targetPolicy: NSApplication.ActivationPolicy = (welcomeOpen || debugOpen) ? .regular : .accessory
        activeCompanionActivationPolicy = targetPolicy
        if Bundle.main.bundleIdentifier == "com.voxflow.inputmethod.macos" {
            NSApplication.shared.setActivationPolicy(targetPolicy)
        }
    }

    private func startDebugTelemetryRefreshTimerIfNeeded() {
        guard isDebugInspectorVisible, !debugTelemetryTimerCleanup.isArmed else {
            return
        }
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now() + .milliseconds(200), repeating: .milliseconds(200))
        timer.setEventHandler { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.isDebugInspectorVisible else { return }
                self.refreshDebugTelemetry()
            }
        }
        timer.resume()
        debugTelemetryTimerCleanup.replace(timer)
    }

    private func triggerAutoNcnnComparisonFetchIfPermitted() {
        debugCaptureStore.refreshModelAvailability(aneRunner: aneRunner)
        guard !debugCaptureStore.ncnnModelState.isReady,
              !debugCaptureStore.ncnnModelState.isDownloading
        else {
            return
        }
        let disableFetch = (launchEnvironment["VOXFLOW_DISABLE_AUTO_MODEL_FETCH"]
            ?? ProcessInfo.processInfo.environment["VOXFLOW_DISABLE_AUTO_MODEL_FETCH"]
            ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        guard disableFetch.isEmpty || disableFetch == "0" || disableFetch == "false" else {
            return
        }
        downloadNcnnComparisonModelsFromUI()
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

    private func ensureBeanPumpTimerRunning() {
        guard beanBluetoothClient?.enableHardwareBluetooth == true,
              !beanPumpTimerCleanup.isArmed,
              let sessionRef = coreSession,
              let beanRef = beanSession
        else {
            return
        }
        let timer = Self.makeBeanPumpTimer(
            queue: sessionQueue,
            sessionRef: sessionRef,
            beanRef: beanRef,
            beanClient: beanBluetoothClient,
            routingBox: beanRoutingBox,
            shadowBox: shadowStateBox,
            coordinator: self
        )
        beanPumpTimerCleanup.replace(timer)
    }

    private func pumpBeanSessionNow(at explicitNow: MonotonicMillis? = nil) {
        guard let sessionRef = coreSession,
              let beanRef = beanSession
        else {
            return
        }
        let queue = sessionQueue
        let client = beanBluetoothClient
        let routingBox = beanRoutingBox
        let shadowBox = shadowStateBox
        queue.async { [weak self] in
            Self.stepBeanPumpOnSessionQueue(
                session: sessionRef,
                beanSession: beanRef,
                beanClient: client,
                routingBox: routingBox,
                shadowBox: shadowBox,
                coordinator: self,
                at: explicitNow
            )
        }
    }

    fileprivate func applyBeanDriveOutcomeOnMainActor(
        _ outcome: BeanDriveSnapshot,
        handleButtonStart: Bool,
        triggeredAt: MonotonicMillis?
    ) {
        if beanStatus != outcome {
            beanStatus = outcome
        }
        if isDebugInspectorVisible, let beanSession {
            let stats = beanSession.debugStats()
            if beanDebugStats != stats {
                beanDebugStats = stats
            }
        }
        if outcome.phase.isReadyForCapture && audioEngine.isCapturing {
            isWantingMic = false
            audioEngine.stopCapture()
        }
        if outcome.phase == .unpaired && !(beanSession?.hasPersistedBeanPairing ?? false) {
            beanPumpTimerCleanup.replace(nil)
        } else if outcome.phase.requiresPeriodicPump || (beanSession?.hasPersistedBeanPairing ?? false) {
            ensureBeanPumpTimerRunning()
        }

        if handleButtonStart {
            let ctx = captureCurrentEditorContext()
            prepareUtteranceCaptureContext(ctx)
            activeUtteranceSource = .ankerBeanBLE
            guard let sessionRef = coreSession,
                  let beanRef = beanSession
            else {
                return
            }
            let client = beanBluetoothClient
            let routingBox = beanRoutingBox
            let shadowBox = shadowStateBox
            routingBox.withLock { $0.hostWantsBeanCapture = true }
            sessionQueue.async { [weak self] in
                let startAt = triggeredAt ?? .now()
                let state = sessionRef.stateTag
                if state == .idle || state == .committedWatch || state == .notice {
                    try? sessionRef.triggerDown(at: startAt, context: ctx)
                    try? sessionRef.triggerUp(at: MonotonicMillis(startAt.rawValue + 10))
                }
                Self.stepBeanPumpOnSessionQueue(
                    session: sessionRef,
                    beanSession: beanRef,
                    beanClient: client,
                    routingBox: routingBox,
                    shadowBox: shadowBox,
                    coordinator: self,
                    at: MonotonicMillis(startAt.rawValue + 12)
                )
            }
        }
    }

    nonisolated private static func makeBeanPumpTimer(
        queue: DispatchQueue,
        sessionRef: VoxCoreSession,
        beanRef: VoxBeanSession,
        beanClient: AnkerBeanBluetoothClient?,
        routingBox: OSAllocatedUnfairLock<BeanRoutingState>,
        shadowBox: OSAllocatedUnfairLock<VoxSessionStateTag>,
        coordinator: VoxFlowCoordinator
    ) -> DispatchSourceTimer {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + .milliseconds(30), repeating: .milliseconds(30))
        timer.setEventHandler { [weak coordinator, weak beanClient] in
            stepBeanPumpOnSessionQueue(
                session: sessionRef,
                beanSession: beanRef,
                beanClient: beanClient,
                routingBox: routingBox,
                shadowBox: shadowBox,
                coordinator: coordinator,
                at: nil
            )
        }
        timer.resume()
        return timer
    }

    nonisolated private static func stepBeanPumpOnSessionQueue(
        session: VoxCoreSession,
        beanSession: VoxBeanSession,
        beanClient: AnkerBeanBluetoothClient?,
        routingBox: OSAllocatedUnfairLock<BeanRoutingState>,
        shadowBox: OSAllocatedUnfairLock<VoxSessionStateTag>,
        coordinator: VoxFlowCoordinator?,
        at explicitNow: MonotonicMillis?
    ) {
        let now = explicitNow ?? .now()
        let hostWants = routingBox.withLock { $0.hostWantsBeanCapture } || session.isMicActive
        guard let outcome = try? session.driveBean(
            beanSession,
            hostWantsCapture: hostWants,
            at: now
        ) else {
            return
        }
        beanClient?.drainTransportCommands()

        routingBox.withLock { state in
            state.phase = outcome.phase
            if !outcome.phase.isReadyForCapture {
                state.hostWantsBeanCapture = false
            }
        }

        if outcome.buttonCommitRequested && session.stateTag == .capturing {
            try? session.enterPressed(at: now)
            _ = try? session.driveBean(beanSession, hostWantsCapture: false, at: now)
            beanClient?.drainTransportCommands()
        }
        if outcome.streamLost && session.stateTag == .capturing {
            try? session.micDisconnected(at: now)
        }

        drainSessionObservationsIfNeeded(session: session, coordinator: coordinator)
        let updatedState = session.stateTag
        shadowBox.withLock { $0 = updatedState }

        let needsStart = outcome.buttonStartRequested
        DispatchQueue.main.async { [weak coordinator] in
            MainActor.assumeIsolated {
                coordinator?.applyBeanDriveOutcomeOnMainActor(
                    outcome,
                    handleButtonStart: needsStart,
                    triggeredAt: explicitNow
                )
            }
        }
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
