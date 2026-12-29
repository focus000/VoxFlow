import Foundation
import Observation
import VoxFlowSharedIPC
import os

#if canImport(ActivityKit)
@preconcurrency import ActivityKit
#endif

#if canImport(UIKit)
import UIKit
#endif

/// Exhaustive companion engine state (`principle-model-the-domain`, zero scattered booleans).
public enum CompanionEngineState: Sendable, Equatable {
    case cold
    case prewarmingANE
    case armedStandby
    case capturing(mode: SharedTriggerMode, profile: SharedContextProfile)
    case polishing(profile: SharedContextProfile)
    case pausedMuted
    case microphonePermissionRequired
}

/// Persistent `UserLexicon` entry learned from 15-second post-commit user edits.
public struct UserLexiconItem: Codable, Hashable, Sendable, Identifiable {
    public let id: UUID
    public let spokenForm: String
    public let preferredForm: String
    public let learnedCount: Int

    public init(
        id: UUID = UUID(),
        spokenForm: String,
        preferredForm: String,
        learnedCount: Int = 1
    ) {
        self.id = id
        self.spokenForm = spokenForm
        self.preferredForm = preferredForm
        self.learnedCount = learnedCount
    }

    public static func encodeFFIHotwordsJSON(_ items: [UserLexiconItem]) -> String? {
        let payloads = items.map { FFILexiconEntryPayload(from: $0) }
        guard let data = try? JSONEncoder().encode(payloads) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }
}

/// Rust `LexiconEntry` FFI wire payload passed to `vf_session_set_hotwords_json`.
public struct FFILexiconEntryPayload: Codable, Equatable, Sendable {
    public let canonical: String
    public let aliases: [String]
    public let phoneticKeys: [String]
    public let boostScore: Float
    public let observationCount: UInt32
    public let source: String

    enum CodingKeys: String, CodingKey {
        case canonical
        case aliases
        case phoneticKeys = "phonetic_keys"
        case boostScore = "boost_score"
        case observationCount = "observation_count"
        case source
    }

    public init(from item: UserLexiconItem, boostScore: Float = 2.5) {
        self.canonical = item.preferredForm
        let trimmedSpoken = item.spokenForm.trimmingCharacters(in: .whitespacesAndNewlines)
        self.aliases = trimmedSpoken.isEmpty ? [] : [item.spokenForm]
        self.phoneticKeys = []
        self.boostScore = boostScore
        self.observationCount = UInt32(max(1, item.learnedCount))
        self.source = "ImplicitAutoLearned"
    }
}

/// Single `@Observable` `@MainActor` store coordinating `BackgroundAudioEngine`, `CoreMLANERunner`, `VoxFlowSharedRing`, and `ActivityKit`.
@Observable
@MainActor
public final class VoxFlowAppStore {
    public private(set) var engineState: CompanionEngineState = .cold
    public private(set) var hardwareProfile: IOSHardwareProfile
    public private(set) var scratchpadText: String = ""
    public private(set) var sandboxText: String = ""
    public private(set) var lexiconItems: [UserLexiconItem] = []
    public private(set) var waveformBars: NineBarVector = .idleFloor
    public private(set) var elapsedSeconds: Int = 0
    public private(set) var extensionDirtyMemoryMB: Double = 0.0
    public private(set) var beanStatus: IOSBeanStatusSnapshot = .unpaired
    public let beanManager: AnkerBeanBluetoothManager

    private let logger = Logger(subsystem: "com.voxflow.ios.app", category: "AppStore")
    private var sharedRing: VoxFlowSharedRing?
    private var aneRunner: CoreMLANERunner?
    private var ffiBridge: VoxFlowFFISessionBridge?
    private var audioEngine: BackgroundAudioEngine?
    private var commandObserver: DarwinNotificationObserver?
    private var heartbeatTask: Task<Void, Never>?
    private var beanPumpTask: Task<Void, Never>?
    private var prewarmedANEForBean: Bool = false
    private var lastProcessedCmdGen: UInt64 = 0
    private var latestKnownProfile: SharedContextProfile = .proseDocument

    #if canImport(ActivityKit) && os(iOS)
    private var liveActivity: Activity<VoxFlowActivityAttributes>?
    #endif

    public init(
        hardwareProfile: IOSHardwareProfile = HardwareErrataDetector.probeCurrentDevice(),
        customShmURL: URL? = nil,
        customBeanStorageURL: URL? = nil,
        enableHardwareBluetooth: Bool = true
    ) {
        self.hardwareProfile = hardwareProfile
        let createdBeanManager = AnkerBeanBluetoothManager(
            storageDirectory: customBeanStorageURL,
            enableHardwareBluetooth: enableHardwareBluetooth
        )
        self.beanManager = createdBeanManager
        self.beanStatus = createdBeanManager.statusSnapshot()
        let correlationId = UUID().uuidString
        logger.notice("Initializing VoxFlowAppStore trace=\(correlationId, privacy: .public) machine=\(hardwareProfile.machineIdentifier, privacy: .public)")

        do {
            let ring = if let customShmURL {
                try VoxFlowSharedRing(shmURL: customShmURL, createIfMissing: true)
            } else {
                try VoxFlowSharedRing(createIfMissing: true)
            }
            let runner = CoreMLANERunner(hardwareProfile: hardwareProfile, sharedRing: ring)
            let bridge = VoxFlowFFISessionBridge(runner: runner)
            let audio = BackgroundAudioEngine(ffiBridge: bridge, sharedRing: ring)

            self.sharedRing = ring
            self.aneRunner = runner
            self.ffiBridge = bridge
            self.audioEngine = audio
        } catch {
            logger.error("Shared ring startup error trace=\(correlationId, privacy: .public)")
        }

        loadPersistedLexicon()
        installCommandObserver()
        wireAnkerBeanManager()
    }

    public func updateSandboxText(_ text: String) {
        sandboxText = text
    }

    public func updateScratchpadText(_ text: String) {
        scratchpadText = text
    }

    public func clearScratchpad() {
        scratchpadText = ""
    }

    /// Prewarms CoreML ANE bundles off `@MainActor` and arms the background audio session.
    public func armEngineIfNeeded() async {
        guard engineState == .cold || engineState == .microphonePermissionRequired else { return }
        engineState = .prewarmingANE
        _ = await CoreMLANERunner.requestSpeechRecognitionPermission()
        if let runner = aneRunner {
            await runner.prewarmModels()
            prewarmedANEForBean = true
        }
        if beanManager.hasPersistedBeanPairing {
            beanManager.activateIfPersistedPairingExists()
            ensureBeanPumpLoopRunning()
        }
        do {
            try audioEngine?.startBackgroundSession()
            engineState = .armedStandby
            publishHeartbeat()
            startLiveActivityIfSupported()
            startPeriodicHeartbeatLoop()
        } catch {
            engineState = .microphonePermissionRequired
            logger.error("Microphone session activation denied")
        }
    }

    /// Handles `< 150ms` `voxflow://arm-session` cold handoff from `VoxFlowKeyboardExtension` and auto-returns to host app when armed.
    public func handleIncomingURL(_ url: URL) async {
        guard url.scheme == "voxflow", url.host() == "arm-session" else { return }
        await armEngineIfNeeded()
        guard engineState != .microphonePermissionRequired || beanStatus.phase.isConnectedAndReady else {
            return
        }
        processPendingKeyboardCommand()
        returnToPreviousHostAppQuickly()
    }

    public func toggleScratchpadCapture() {
        let now = VoxFlowSharedRing.monotonicMillis()
        switch engineState {
        case .capturing:
            if !scratchpadText.isEmpty && !scratchpadText.hasSuffix(" ") {
                scratchpadText.append(" ")
            }
            engineState = .polishing(profile: .proseDocument)
            let refined = CoreMLANERunner.applyDeterministicSpeechPolish(scratchpadText, profile: .proseDocument)
            if !refined.isEmpty {
                scratchpadText = refined
            }
            engineState = .armedStandby
            publishHeartbeat()
        case .armedStandby, .cold:
            Task {
                await armEngineIfNeeded()
                if engineState == .armedStandby {
                    engineState = .capturing(mode: .toggleToTalk, profile: .proseDocument)
                    let ctx = SharedFieldContext(
                        timestamp: now,
                        command: .triggerDown,
                        keyboardTypeTag: 0,
                        profile: .proseDocument,
                        isSecureTextEntry: false,
                        supportsMarkedText: true,
                        hasFullAccess: true,
                        hostBundleId: "com.voxflow.ios",
                        beforeInput: scratchpadText,
                        afterInput: "",
                        selectedText: ""
                    )
                    ffiBridge?.applyIpcFieldContext(ctx)
                    publishHeartbeat()
                }
            }
        default:
            break
        }
    }

    public func toggleMicrophoneMute() {
        guard let audioEngine else { return }
        let nextMuted = !audioEngine.muted
        audioEngine.setMuted(nextMuted)
        engineState = nextMuted ? .pausedMuted : .armedStandby
        publishHeartbeat()
        updateLiveActivityState()
    }

    public func endBackgroundSession() {
        heartbeatTask?.cancel()
        heartbeatTask = nil
        beanPumpTask?.cancel()
        beanPumpTask = nil
        audioEngine?.stopBackgroundSession()
        engineState = .cold
        publishHeartbeat()
        endLiveActivity()
    }

    /// Starts an 8-second one-click BLE pairing scan for the Anker Recording Bean (`D3200`).
    public func pairAnkerBean(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        beanManager.pairOneClick(now: now)
        beanStatus = beanManager.statusSnapshot()
        ensureBeanPumpLoopRunning()
        stepAnkerBeanSession(now: now)
    }

    /// Unpairs the stored Anker Recording Bean (`D3200`), deletes `bean_pairing_v1.json`, and disconnects BLE.
    public func unpairAnkerBean(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        beanManager.unpair(now: now)
        audioEngine?.setExternalBeanCaptureActive(false)
        beanStatus = beanManager.statusSnapshot()
        beanPumpTask?.cancel()
        beanPumpTask = nil
        publishHeartbeat()
    }

    /// Toggles `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle).
    public func toggleAnkerBeanHotMic(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        beanManager.setHotMicStandby(!beanStatus.hotMicStandby, now: now)
        ensureBeanPumpLoopRunning()
        stepAnkerBeanSession(now: now)
    }

    /// Imports `d3200-auth.json` or `BeanBindingCredentials` UTF-8 JSON directly into `AnkerBeanBluetoothManager`.
    @discardableResult
    public func importAnkerBeanBindingKeyJSON(
        _ json: String,
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) -> Bool {
        let trimmed = json.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let ok = beanManager.importCredentialsJSON(trimmed, now: now)
        if ok {
            ensureBeanPumpLoopRunning()
            stepAnkerBeanSession(now: now)
        }
        return ok
    }

    /// Reads `d3200-auth.json` or `BeanBindingCredentials` JSON from `UIPasteboard.general` without mutating clipboard contents.
    public func pasteAnkerBeanBindingKeyFromClipboard() {
        #if canImport(UIKit) && os(iOS)
        if let raw = UIPasteboard.general.string {
            _ = importAnkerBeanBindingKeyJSON(raw)
        }
        #endif
    }

    /// Drives a single deterministic `AnkerBeanBluetoothManager` pump step at `now`.
    public func stepAnkerBeanSession(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        guard let ffiBridge else {
            beanStatus = beanManager.statusSnapshot()
            return
        }
        let outcome = beanManager.driveSession(
            ffiBridge: ffiBridge,
            hostWantsCapture: ffiBridge.isMicActive,
            now: now
        )
        beanStatus = outcome
        let beanConnected = outcome.phase.isConnectedAndReady
        audioEngine?.setExternalBeanCaptureActive(beanConnected)

        if beanConnected {
            prewarmANEForConnectedBeanIfNeeded()
            if heartbeatTask == nil {
                startPeriodicHeartbeatLoop()
            }
        }

        if outcome.buttonStartRequested {
            let fieldCtx = resolveActiveOrDefaultFieldContext(now: now)
            latestKnownProfile = fieldCtx.profile
            ffiBridge.latchBeanButtonToggleCapture(context: fieldCtx, now: now)
            let latched = beanManager.driveSession(
                ffiBridge: ffiBridge,
                hostWantsCapture: true,
                now: Millis(rawValue: now.rawValue + 12)
            )
            beanStatus = latched
            engineState = .capturing(mode: .toggleToTalk, profile: fieldCtx.profile)
        }

        if outcome.buttonCommitRequested {
            ffiBridge.commitBeanButtonUtterance(now: now)
            _ = beanManager.driveSession(
                ffiBridge: ffiBridge,
                hostWantsCapture: false,
                now: now
            )
            refreshStateFromFFI(latestProfile: latestKnownProfile)
        }

        if outcome.streamLost && ffiBridge.isMicActive {
            ffiBridge.handleMicDisconnected(now: now)
            refreshStateFromFFI(latestProfile: latestKnownProfile)
        }

        let currentPhase = SharedSessionPhase(ffiTag: ffiBridge.currentStateTag)
        beanManager.reconcileBackgroundExecutionAssertion(
            beanPhase: beanStatus.phase,
            sessionPhase: currentPhase
        )

        if let ring = sharedRing,
           case let .value(wave) = try? ring.readWaveform(maxRetries: 8),
           wave.frameSeq > 0
        {
            waveformBars = wave.bars
            elapsedSeconds = Int(wave.elapsed.rawValue / 1_000)
        }

        publishHeartbeat()
        updateLiveActivityState()

        if beanStatus.phase == .unpaired && !beanManager.hasPersistedBeanPairing {
            beanPumpTask?.cancel()
            beanPumpTask = nil
        }
    }

    public func deleteLexiconItem(id: UUID) {
        if let removed = lexiconItems.first(where: { $0.id == id }) {
            logger.debug("Removed lexicon item preferred=\(removed.preferredForm, privacy: .private)")
        }
        lexiconItems.removeAll(where: { $0.id == id })
        persistLexiconIdempotently()
        syncLexiconToFFI()
    }

    public func openSystemKeyboardSettings() {
        #if canImport(UIKit) && os(iOS)
        if let url = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(url)
        }
        #endif
    }

    private func installCommandObserver() {
        commandObserver = DarwinNotificationObserver(channel: .command) { [weak self] in
            Task { @MainActor [weak self] in
                self?.processPendingKeyboardCommand()
            }
        }
    }

    private func processPendingKeyboardCommand() {
        guard let ring = sharedRing else { return }
        let drainedObs = ring.drainLexiconObservations()
        if !drainedObs.isEmpty {
            ingestLearnedObservations(drainedObs)
        }

        let dirtyBytes = ring.readExtensionDirtyBytes()
        if dirtyBytes > 0 {
            extensionDirtyMemoryMB = Double(dirtyBytes) / (1024.0 * 1024.0)
        }

        guard case let .value(ctx) = try? ring.readFieldContext(maxRetries: 128),
              ctx.cmdGen > lastProcessedCmdGen else {
            return
        }
        lastProcessedCmdGen = ctx.cmdGen

        switch ctx.command {
        case .toggleMute:
            toggleMicrophoneMute()
            return
        case .endSession:
            ffiBridge?.applyIpcFieldContext(ctx)
            endBackgroundSession()
            return
        default:
            break
        }

        ffiBridge?.applyIpcFieldContext(ctx)
        latestKnownProfile = ctx.profile
        refreshStateFromFFI(latestProfile: ctx.profile)
        if beanStatus.phase.isConnectedAndReady {
            stepAnkerBeanSession(now: ctx.timestamp)
        } else {
            publishHeartbeat()
            updateLiveActivityState()
        }
    }

    private func refreshStateFromFFI(latestProfile: SharedContextProfile) {
        guard let ffiBridge else { return }
        let phase = SharedSessionPhase(ffiTag: ffiBridge.currentStateTag)
        switch phase {
        case .capturing:
            engineState = .capturing(mode: .pushToTalk, profile: latestProfile)
        case .polishing, .injecting:
            engineState = .polishing(profile: latestProfile)
        case .idle, .committedWatch, .notice:
            if audioEngine?.muted == true {
                engineState = .pausedMuted
            } else if engineState != .cold || beanStatus.phase.isConnectedAndReady {
                engineState = .armedStandby
            }
        }
    }

    private func wireAnkerBeanManager() {
        beanManager.onEvent = { [weak self] in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.ensureBeanPumpLoopRunning()
                self.stepAnkerBeanSession()
            }
        }
        if beanManager.hasPersistedBeanPairing {
            beanManager.activateIfPersistedPairingExists()
            ensureBeanPumpLoopRunning()
        }
    }

    private func ensureBeanPumpLoopRunning() {
        guard beanManager.enableHardwareBluetooth, beanPumpTask == nil else { return }
        beanPumpTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(30))
                guard let self, !Task.isCancelled else { break }
                self.stepAnkerBeanSession()
            }
        }
    }

    private func prewarmANEForConnectedBeanIfNeeded() {
        guard !prewarmedANEForBean else {
            if engineState == .cold {
                engineState = .armedStandby
            }
            return
        }
        prewarmedANEForBean = true
        if engineState == .cold {
            engineState = .armedStandby
        }
        let runner = aneRunner
        Task { @MainActor [weak self] in
            await runner?.prewarmModels()
            self?.publishHeartbeat()
        }
    }

    private func resolveActiveOrDefaultFieldContext(now: Millis) -> SharedFieldContext {
        if let ring = sharedRing,
           case let .value(existing) = try? ring.readFieldContext(maxRetries: 32),
           existing.cmdGen > 0
        {
            return SharedFieldContext(
                cmdGen: existing.cmdGen,
                timestamp: now,
                command: .triggerDown,
                keyboardTypeTag: existing.keyboardTypeTag,
                profile: existing.profile,
                chineseScriptTag: existing.chineseScriptTag,
                isSecureTextEntry: existing.isSecureTextEntry,
                supportsMarkedText: existing.supportsMarkedText,
                hasFullAccess: existing.hasFullAccess,
                hostBundleId: existing.hostBundleId,
                beforeInput: existing.beforeInput,
                afterInput: existing.afterInput,
                selectedText: existing.selectedText
            )
        }
        return SharedFieldContext(
            timestamp: now,
            command: .triggerDown,
            keyboardTypeTag: 0,
            profile: .proseDocument,
            isSecureTextEntry: false,
            supportsMarkedText: true,
            hasFullAccess: true,
            hostBundleId: "com.voxflow.ios.ankerbean",
            beforeInput: "",
            afterInput: "",
            selectedText: ""
        )
    }

    private func startPeriodicHeartbeatLoop() {
        heartbeatTask?.cancel()
        heartbeatTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                guard let self, !Task.isCancelled else { break }
                let now = VoxFlowSharedRing.monotonicMillis()
                self.ffiBridge?.tickTimer(now: now)
                if let ring = self.sharedRing,
                   case let .value(wave) = try? ring.readWaveform(maxRetries: 16),
                   wave.frameSeq > 0 {
                    self.waveformBars = wave.bars
                    self.elapsedSeconds = Int(wave.elapsed.rawValue / 1_000)
                }
                self.publishHeartbeat()
                self.updateLiveActivityState()
            }
        }
    }

    private func publishHeartbeat() {
        guard let ring = sharedRing else { return }
        var flags: UInt32 = 0
        let beanConnected = beanStatus.phase.isConnectedAndReady
        if beanConnected || (engineState != .cold && engineState != .microphonePermissionRequired) {
            flags |= VF_IOS_FLAG_APP_WARM.rawValue
            flags |= VF_IOS_FLAG_ANE_READY.rawValue
        }
        if beanConnected {
            flags |= VF_IOS_FLAG_BEAN_CONNECTED.rawValue
        }
        if ffiBridge?.isMicActive == true || beanStatus.beanCapturingAudio {
            flags |= VF_IOS_FLAG_MIC_ACTIVE.rawValue
        }
        if audioEngine?.muted == true {
            flags |= VF_IOS_FLAG_MIC_MUTED.rawValue
        }
        if hardwareProfile.requiresA16Fp16EncoderFallback {
            flags |= VF_IOS_FLAG_A16_FP16_GUARD.rawValue
        }

        let phase: SharedSessionPhase = switch engineState {
        case .capturing: .capturing
        case .polishing: .polishing
        default: .idle
        }
        ring.writeContainingAppHeartbeat(
            phase: phase,
            statusFlags: flags,
            sessionId: ffiBridge?.currentSessionId ?? .none
        )
    }

    private func ingestLearnedObservations(_ observations: [LearnedLexiconObservation]) {
        var changed = false
        for obs in observations {
            logger.debug("Ingesting implicit edit orig=\(obs.original, privacy: .private) corr=\(obs.corrected, privacy: .private)")
            if let idx = lexiconItems.firstIndex(where: { $0.spokenForm.caseInsensitiveCompare(obs.original) == .orderedSame }) {
                let existing = lexiconItems[idx]
                lexiconItems[idx] = UserLexiconItem(
                    id: existing.id,
                    spokenForm: existing.spokenForm,
                    preferredForm: obs.corrected,
                    learnedCount: existing.learnedCount + 1
                )
            } else {
                lexiconItems.insert(
                    UserLexiconItem(spokenForm: obs.original, preferredForm: obs.corrected, learnedCount: 1),
                    at: 0
                )
            }
            changed = true
        }
        if changed {
            persistLexiconIdempotently()
            syncLexiconToFFI()
        }
    }

    private func lexiconFileURL() -> URL? {
        if let groupURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: VoxFlowSharedRing.appGroupIdentifier
        ) {
            return groupURL.appending(path: "user_lexicon_v1.json", directoryHint: .notDirectory)
        }
        return FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?
            .appending(path: "user_lexicon_v1.json", directoryHint: .notDirectory)
    }

    private func loadPersistedLexicon() {
        guard let url = lexiconFileURL(),
              let data = try? Data(contentsOf: url),
              let decoded = try? JSONDecoder().decode([UserLexiconItem].self, from: data) else {
            lexiconItems = [
                UserLexiconItem(spokenForm: "Vox Flow", preferredForm: "VoxFlow", learnedCount: 2),
                UserLexiconItem(spokenForm: "西加加", preferredForm: "C++", learnedCount: 2)
            ]
            syncLexiconToFFI()
            return
        }
        lexiconItems = decoded
        syncLexiconToFFI()
    }

    private func persistLexiconIdempotently() {
        guard let targetURL = lexiconFileURL(),
              let encoded = try? JSONEncoder().encode(lexiconItems) else {
            return
        }
        let tempURL = targetURL.deletingLastPathComponent()
            .appending(path: "user_lexicon_v1.tmp.\(UUID().uuidString).json", directoryHint: .notDirectory)
        do {
            try encoded.write(to: tempURL, options: .atomic)
            _ = try FileManager.default.replaceItemAt(targetURL, withItemAt: tempURL)
        } catch {
            try? FileManager.default.removeItem(at: tempURL)
        }
    }

    private func syncLexiconToFFI() {
        guard let json = UserLexiconItem.encodeFFIHotwordsJSON(lexiconItems) else {
            return
        }
        if let rc = ffiBridge?.syncHotwordsJSON(json), rc != 0 {
            logger.error("vf_session_set_hotwords_json failed status=\(rc, privacy: .public)")
        }
    }

    private func startLiveActivityIfSupported() {
        #if canImport(ActivityKit) && os(iOS)
        guard ActivityAuthorizationInfo().areActivitiesEnabled, liveActivity == nil else { return }
        let attrs = VoxFlowActivityAttributes()
        let initial = currentLiveActivityContentState()
        liveActivity = try? Activity.request(
            attributes: attrs,
            content: ActivityContent(state: initial, staleDate: nil),
            pushType: nil
        )
        #endif
    }

    private func updateLiveActivityState() {
        #if canImport(ActivityKit) && os(iOS)
        guard let liveActivity else { return }
        let state = currentLiveActivityContentState()
        Task {
            await liveActivity.update(ActivityContent(state: state, staleDate: nil))
        }
        #endif
    }

    private func endLiveActivity() {
        #if canImport(ActivityKit) && os(iOS)
        guard let liveActivity else { return }
        let finalState = VoxFlowLiveActivityState(phase: .idle, isMicMuted: true)
        self.liveActivity = nil
        Task {
            await liveActivity.end(ActivityContent(state: finalState, staleDate: nil), dismissalPolicy: .immediate)
        }
        #endif
    }

    private func currentLiveActivityContentState() -> VoxFlowLiveActivityState {
        switch engineState {
        case let .capturing(mode, profile):
            VoxFlowLiveActivityState(
                sessionId: ffiBridge?.currentSessionId ?? .none,
                phase: .capturing,
                triggerMode: mode,
                contextProfile: profile,
                isMicMuted: false,
                elapsedSeconds: elapsedSeconds,
                bars: waveformBars
            )
        case let .polishing(profile):
            VoxFlowLiveActivityState(
                sessionId: ffiBridge?.currentSessionId ?? .none,
                phase: .polishing,
                triggerMode: .pushToTalk,
                contextProfile: profile,
                isMicMuted: false,
                elapsedSeconds: elapsedSeconds,
                bars: waveformBars
            )
        case .pausedMuted:
            VoxFlowLiveActivityState(
                sessionId: .none,
                phase: .idle,
                triggerMode: .pushToTalk,
                contextProfile: .proseDocument,
                isMicMuted: true,
                elapsedSeconds: 0,
                bars: .idleFloor
            )
        default:
            VoxFlowLiveActivityState(
                sessionId: .none,
                phase: .idle,
                triggerMode: .pushToTalk,
                contextProfile: .proseDocument,
                isMicMuted: false,
                elapsedSeconds: 0,
                bars: .idleFloor
            )
        }
    }

    private func returnToPreviousHostAppQuickly() {
        #if canImport(UIKit) && os(iOS)
        let suspendSelector = sel_registerName("suspend")
        if UIApplication.shared.responds(to: suspendSelector) {
            UIApplication.shared.perform(suspendSelector)
        }
        #endif
    }
}
