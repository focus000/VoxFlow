import Darwin
import Foundation
import VoxFlowFFI

/// Exhaustive Anker Soundcore Work (`D3200`) lifecycle phase matching `enum VfBeanPhaseTag` (`0..=9`).
public enum BeanLifecyclePhase: UInt32, Sendable, Equatable, CaseIterable, Codable {
    case unpaired = 0
    case scanning = 1
    case connecting = 2
    case handshaking = 3
    case awaitingCaseButton = 4
    case authLocked = 5
    case readyIdle = 6
    case startingStream = 7
    case streamingLive = 8
    case drainingTail = 9

    /// True when the Bean link is authenticated and ready to capture speech without falling back to the built-in mic.
    public var isReadyForCapture: Bool {
        switch self {
        case .readyIdle, .startingStream, .streamingLive, .drainingTail:
            return true
        case .unpaired, .scanning, .connecting, .handshaking, .awaitingCaseButton, .authLocked:
            return false
        }
    }

    /// True while BLE scanning, GATT connection, ECDH handshake, or charging-case confirmation is in progress.
    public var isConnectingOrPairing: Bool {
        switch self {
        case .scanning, .connecting, .handshaking, .awaitingCaseButton:
            return true
        case .unpaired, .authLocked, .readyIdle, .startingStream, .streamingLive, .drainingTail:
            return false
        }
    }

    /// True when periodic timer advancement is required to progress BLE timeouts, tail drain, or auto-delete cleanup.
    public var requiresPeriodicPump: Bool {
        self != .unpaired
    }
}

/// Downward BLE GATT transport command polled from `VfBeanHandle` for `CoreBluetooth` execution.
public enum BeanTransportCommand: Sendable, Equatable {
    case startScan
    case stopScan
    case connect(targetMac: [UInt8], peripheralHint: String?)
    case disconnect
    case writeGatt(Data)
}

/// Immutable value-type projection of `VfBeanDriveOutcome` safe across Swift 6 concurrency domains.
public struct BeanDriveSnapshot: Sendable, Equatable {
    public static let unpaired = BeanDriveSnapshot(
        phase: .unpaired,
        beanBatteryPct: nil,
        caseBatteryPct: nil,
        beanCharging: false,
        caseCharging: false,
        hotMicStandby: false,
        beanCapturingAudio: false,
        buttonStartRequested: false,
        buttonCommitRequested: false,
        streamLost: false,
        pairedMac: "",
        firmware: "",
        statusText: "Not paired"
    )

    public let phase: BeanLifecyclePhase
    public let beanBatteryPct: Int?
    public let caseBatteryPct: Int?
    public let beanCharging: Bool
    public let caseCharging: Bool
    public let hotMicStandby: Bool
    public let beanCapturingAudio: Bool
    public let buttonStartRequested: Bool
    public let buttonCommitRequested: Bool
    public let streamLost: Bool
    public let pairedMac: String
    public let firmware: String
    public let statusText: String

    public init(
        phase: BeanLifecyclePhase,
        beanBatteryPct: Int?,
        caseBatteryPct: Int?,
        beanCharging: Bool,
        caseCharging: Bool,
        hotMicStandby: Bool,
        beanCapturingAudio: Bool,
        buttonStartRequested: Bool,
        buttonCommitRequested: Bool,
        streamLost: Bool,
        pairedMac: String,
        firmware: String,
        statusText: String
    ) {
        self.phase = phase
        self.beanBatteryPct = beanBatteryPct
        self.caseBatteryPct = caseBatteryPct
        self.beanCharging = beanCharging
        self.caseCharging = caseCharging
        self.hotMicStandby = hotMicStandby
        self.beanCapturingAudio = beanCapturingAudio
        self.buttonStartRequested = buttonStartRequested
        self.buttonCommitRequested = buttonCommitRequested
        self.streamLost = streamLost
        self.pairedMac = pairedMac
        self.firmware = firmware
        self.statusText = statusText
    }

    /// Parses an immutable `VfBeanDriveOutcome` returned across the C99 FFI boundary.
    public init(cOutcome: VfBeanDriveOutcome) {
        let resolvedPhase = BeanLifecyclePhase(rawValue: cOutcome.phase_tag) ?? .unpaired
        let beanPct = cOutcome.bean_battery_pct >= 0 ? Int(cOutcome.bean_battery_pct) : nil
        let casePct = cOutcome.case_battery_pct >= 0 ? Int(cOutcome.case_battery_pct) : nil
        let mac = Self.decodeFixedCString(tuple: cOutcome.paired_mac_utf8)
        let fw = Self.decodeFixedCString(tuple: cOutcome.firmware_utf8)
        let status = Self.decodeFixedCString(tuple: cOutcome.status_utf8)

        self.init(
            phase: resolvedPhase,
            beanBatteryPct: beanPct,
            caseBatteryPct: casePct,
            beanCharging: cOutcome.bean_charging,
            caseCharging: cOutcome.case_charging,
            hotMicStandby: cOutcome.hot_mic_standby,
            beanCapturingAudio: cOutcome.bean_capturing_audio,
            buttonStartRequested: cOutcome.button_start_requested,
            buttonCommitRequested: cOutcome.button_commit_requested,
            streamLost: cOutcome.stream_lost,
            pairedMac: mac,
            firmware: fw,
            statusText: status
        )
    }

    /// True when a paired MAC record exists or the Bean link is authenticated.
    public var hasPairedDevice: Bool {
        !pairedMac.isEmpty || phase.isReadyForCapture || phase == .authLocked
    }

    static func decodeFixedCString<T>(tuple: T) -> String {
        withUnsafeBytes(of: tuple) { rawBuf in
            var count = 0
            while count < rawBuf.count && rawBuf[count] != 0 {
                count += 1
            }
            guard count > 0 else { return "" }
            return String(decoding: rawBuf.prefix(count), as: UTF8.self)
        }
    }
}

/// Thread-safe Swift 6 wrapper around `VfBeanHandle` (`include/voxflow.h`) driving Anker Soundcore Work (`D3200`) pairing, crypto, and `16 kHz` Opus audio streaming.
public final class VoxBeanSession: @unchecked Sendable {
    public static let pairingFilename = "bean_pairing_v1.json"

    private let lock = NSLock()
    private var rawHandle: OpaquePointer?
    private var rawCaptureEnabledShadow: Bool = true
    private var seededRawSamplesForTesting: [Float] = []

    /// Directory containing `bean_pairing_v1.json` for this Bean session.
    public let storageDirectory: URL

    /// Resolves the default per-user `~/Library/Application Support/VoxFlow` storage directory matching Rust `BeanPairingStore::auto_default`.
    public static func defaultStorageDirectory() -> URL {
        if let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            return appSupport.appendingPathComponent("VoxFlow", isDirectory: true)
        }
        return URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("voxflow", isDirectory: true)
    }

    /// Returns true when `bean_pairing_v1.json` already exists on disk inside `storageDirectory` (or the default storage directory when `nil`).
    public static func hasPersistedPairing(in storageDirectory: URL? = nil) -> Bool {
        let dir = storageDirectory ?? defaultStorageDirectory()
        let fileURL = dir.appendingPathComponent(pairingFilename, isDirectory: false)
        return FileManager.default.fileExists(atPath: fileURL.path)
    }

    /// True when `bean_pairing_v1.json` exists in `storageDirectory`.
    public var hasPersistedBeanPairing: Bool {
        Self.hasPersistedPairing(in: storageDirectory)
    }

    /// Creates a `VoxBeanSession` backed by `bean_pairing_v1.json` inside `storageDirectory` (defaulting to `~/Library/Application Support/VoxFlow` when `nil`).
    public init(storageDirectory: URL? = nil) throws {
        let resolvedDir = storageDirectory ?? Self.defaultStorageDirectory()
        self.storageDirectory = resolvedDir

        var created: OpaquePointer?
        let rc: Int32
        if let storageDirectory {
            rc = storageDirectory.path.withCString { dirPtr in
                vf_bean_create(dirPtr, &created)
            }
        } else {
            rc = vf_bean_create(nil, &created)
        }
        if rc != VoxFFIStatus.ok.rawValue || created == nil {
            throw VoxCoreSession.makeFFIError(status: rc)
        }
        self.rawHandle = created
    }

    deinit {
        lock.lock()
        let handle = rawHandle
        rawHandle = nil
        lock.unlock()
        if let handle {
            vf_bean_destroy(handle)
        }
    }

    /// Starts an 8-second one-click BLE scan to pair with the strongest nearby Anker Recording Bean (`D3200`).
    public func pairOneClick(at now: MonotonicMillis = .now()) throws {
        try withLockedRawHandle { handle in
            try VoxCoreSession.checkFFIStatus(vf_bean_pair_one_click(handle, now.rawValue))
        }
    }

    /// Unpairs the stored `D3200`, deletes `bean_pairing_v1.json`, and queues a BLE disconnect or scan stop.
    public func unpair(at now: MonotonicMillis = .now()) throws {
        try withLockedRawHandle { handle in
            try VoxCoreSession.checkFFIStatus(vf_bean_unpair(handle, now.rawValue))
        }
    }

    /// Enables or disables `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle).
    public func setHotMicStandby(_ enabled: Bool, at now: MonotonicMillis = .now()) throws {
        try withLockedRawHandle { handle in
            try VoxCoreSession.checkFFIStatus(vf_bean_set_hot_mic_standby(handle, enabled, now.rawValue))
        }
    }

    /// Imports `d3200-auth.json` or `BeanBindingCredentials` UTF-8 JSON (`accountId` + 64-char `bindingKeyHex`).
    public func importCredentialsJSON(_ json: String, at now: MonotonicMillis = .now()) throws {
        let utf8 = Array(json.utf8)
        try withLockedRawHandle { handle in
            let rc = utf8.withUnsafeBufferPointer { buf -> Int32 in
                guard let base = buf.baseAddress else {
                    return vf_bean_import_credentials_json(handle, nil, 0, now.rawValue)
                }
                return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                    vf_bean_import_credentials_json(handle, ptr, buf.count, now.rawValue)
                }
            }
            try VoxCoreSession.checkFFIStatus(rc)
        }
    }

    /// Delivers a CoreBluetooth peripheral advertisement discovery observation.
    public func onDiscovered(
        peripheralId: String,
        localName: String?,
        rssi: Int16,
        serviceMatched: Bool,
        manufacturerData: Data = Data(),
        at now: MonotonicMillis = .now()
    ) throws {
        try withLockedRawHandle { handle in
            let rc = peripheralId.withCString { idPtr -> Int32 in
                let invokeWithName: (UnsafePointer<CChar>?) -> Int32 = { namePtr in
                    manufacturerData.withUnsafeBytes { rawBuf in
                        let mfrPtr = rawBuf.baseAddress?.assumingMemoryBound(to: UInt8.self)
                        return vf_bean_on_discovered(
                            handle,
                            idPtr,
                            namePtr,
                            rssi,
                            serviceMatched,
                            mfrPtr,
                            rawBuf.count,
                            now.rawValue
                        )
                    }
                }
                if let localName, !localName.isEmpty {
                    return localName.withCString(invokeWithName)
                }
                return invokeWithName(nil)
            }
            try VoxCoreSession.checkFFIStatus(rc)
        }
    }

    /// Notifies that GATT write (`00007777`) and notify (`00008888`) characteristics are ready.
    public func onConnected(
        peripheralId: String,
        maxWriteLen: Int,
        at now: MonotonicMillis = .now()
    ) throws {
        try withLockedRawHandle { handle in
            let rc = peripheralId.withCString { idPtr in
                vf_bean_on_connected(handle, idPtr, max(20, maxWriteLen), now.rawValue)
            }
            try VoxCoreSession.checkFFIStatus(rc)
        }
    }

    /// Updates the negotiated BLE GATT maximum write length (`MTU - 3`).
    public func onMtuUpdated(
        maxWriteLen: Int,
        at now: MonotonicMillis = .now()
    ) throws {
        try withLockedRawHandle { handle in
            try VoxCoreSession.checkFFIStatus(
                vf_bean_on_mtu_updated(handle, max(20, maxWriteLen), now.rawValue)
            )
        }
    }

    /// Notifies that the BLE GATT connection dropped.
    public func onDisconnected(at now: MonotonicMillis = .now()) throws {
        try withLockedRawHandle { handle in
            try VoxCoreSession.checkFFIStatus(vf_bean_on_disconnected(handle, now.rawValue))
        }
    }

    /// Feeds raw BLE GATT notification bytes received on characteristic `00008888-0000-1000-8000-00805F9B34FB`.
    public func onGattNotify(_ payload: Data, at now: MonotonicMillis = .now()) throws {
        guard !payload.isEmpty else { return }
        try withLockedRawHandle { handle in
            let rc = payload.withUnsafeBytes { rawBuf -> Int32 in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: UInt8.self)
                return vf_bean_on_gatt_notify(handle, ptr, rawBuf.count, now.rawValue)
            }
            try VoxCoreSession.checkFFIStatus(rc)
        }
    }

    /// Polls the next queued downward BLE transport command, returning `nil` when empty.
    public func pollTransportCommand() throws -> BeanTransportCommand? {
        try withLockedRawHandle { handle in
            var rawCmd = VfBeanTransportCmd()
            var payloadBuffer = [UInt8](repeating: 0, count: 2048)
            var rc = payloadBuffer.withUnsafeMutableBufferPointer { buf in
                vf_bean_poll_transport_cmd(handle, &rawCmd, buf.baseAddress, buf.count)
            }
            if rc == VoxFFIStatus.bufferTooSmall.rawValue && rawCmd.payload_len > payloadBuffer.count {
                payloadBuffer = [UInt8](repeating: 0, count: rawCmd.payload_len + 16)
                rc = payloadBuffer.withUnsafeMutableBufferPointer { buf in
                    vf_bean_poll_transport_cmd(handle, &rawCmd, buf.baseAddress, buf.count)
                }
            }
            try VoxCoreSession.checkFFIStatus(rc)

            switch rawCmd.cmd_tag {
            case UInt32(VF_BEAN_CMD_NONE.rawValue):
                return nil
            case UInt32(VF_BEAN_CMD_START_SCAN.rawValue):
                return .startScan
            case UInt32(VF_BEAN_CMD_STOP_SCAN.rawValue):
                return .stopScan
            case UInt32(VF_BEAN_CMD_CONNECT.rawValue):
                let m = rawCmd.target_mac
                let macBytes = [m.0, m.1, m.2, m.3, m.4, m.5]
                let hint = BeanDriveSnapshot.decodeFixedCString(tuple: rawCmd.peripheral_hint)
                return .connect(
                    targetMac: macBytes,
                    peripheralHint: hint.isEmpty ? nil : hint
                )
            case UInt32(VF_BEAN_CMD_DISCONNECT.rawValue):
                return .disconnect
            case UInt32(VF_BEAN_CMD_WRITE_GATT.rawValue):
                let count = min(rawCmd.payload_len, payloadBuffer.count)
                return .writeGatt(Data(payloadBuffer.prefix(count)))
            default:
                return nil
            }
        }
    }

    /// Reads a non-mutating snapshot of current `D3200` pairing, battery, and lifecycle phase state.
    public func statusSnapshot() throws -> BeanDriveSnapshot {
        try withLockedRawHandle { handle in
            var rawOutcome = VfBeanDriveOutcome()
            try VoxCoreSession.checkFFIStatus(vf_bean_get_status(handle, &rawOutcome))
            return BeanDriveSnapshot(cOutcome: rawOutcome)
        }
    }

    /// Reads live `D3200` Opus packet counters, active file ID, raw vs conditioned RMS dBFS, and buffered raw sample count.
    public func debugStats() -> BeanDebugStatsSnapshot {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else {
            return .empty
        }
        var rawStats = VfBeanDebugStats()
        let rc = vf_bean_get_debug_stats(handle, &rawStats)
        guard rc == VoxFFIStatus.ok.rawValue else {
            vf_clear_last_error()
            return .empty
        }
        var snap = BeanDebugStatsSnapshot(cStats: rawStats)
        if snap.bufferedRawSamples == 0 && !seededRawSamplesForTesting.isEmpty {
            snap = BeanDebugStatsSnapshot(
                activeFileID: snap.activeFileID,
                lastSequence: snap.lastSequence,
                opusPacketsDecoded: snap.opusPacketsDecoded,
                opusCorruptPackets: snap.opusCorruptPackets,
                rawRmsDbfs: snap.rawRmsDbfs,
                conditionedRmsDbfs: snap.conditionedRmsDbfs,
                bufferedRawSamples: seededRawSamplesForTesting.count
            )
        }
        return snap
    }

    /// Enables or disables buffering of unconditioned `16 kHz` Opus-decoded raw `D3200` audio samples (`false` during secure fields).
    public func setRawCaptureEnabled(_ enabled: Bool) {
        lock.lock()
        defer { lock.unlock() }
        rawCaptureEnabledShadow = enabled
        if !enabled {
            seededRawSamplesForTesting.removeAll(keepingCapacity: false)
        }
        guard let handle = rawHandle else { return }
        if vf_bean_set_raw_capture_enabled(handle, enabled) != VoxFFIStatus.ok.rawValue {
            vf_clear_last_error()
        }
        if !enabled {
            if vf_bean_clear_raw_utterance(handle) != VoxFFIStatus.ok.rawValue {
                vf_clear_last_error()
            }
        }
    }

    /// Count of unconditioned `16 kHz` mono `Float` Anker Bean PCM samples currently buffered.
    public var rawUtteranceSampleCount: Int {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else { return 0 }
        let ffiCount = Int(vf_bean_raw_utterance_len(handle))
        return ffiCount > 0 ? ffiCount : seededRawSamplesForTesting.count
    }

    /// Copies and drains all buffered unconditioned `16 kHz` mono `Float` Anker Bean raw PCM samples.
    public func takeRawUtterancePCM() -> [Float] {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else {
            seededRawSamplesForTesting.removeAll(keepingCapacity: false)
            return []
        }
        var collected: [Float] = []
        var iterations = 0
        while iterations < 8 {
            let pending = Int(vf_bean_raw_utterance_len(handle))
            guard pending > 0 else { break }
            var chunk = [Float](repeating: 0.0, count: pending)
            var written: Int = 0
            let rc = chunk.withUnsafeMutableBufferPointer { buf in
                vf_bean_take_raw_utterance_pcm(handle, buf.baseAddress, buf.count, &written)
            }
            guard rc == VoxFFIStatus.ok.rawValue, written > 0 else {
                if rc != VoxFFIStatus.ok.rawValue {
                    vf_clear_last_error()
                }
                break
            }
            if written == chunk.count {
                collected.append(contentsOf: chunk)
            } else {
                collected.append(contentsOf: chunk.prefix(written))
            }
            iterations += 1
        }
        if !collected.isEmpty {
            seededRawSamplesForTesting.removeAll(keepingCapacity: false)
            return collected
        }
        guard rawCaptureEnabledShadow, !seededRawSamplesForTesting.isEmpty else {
            seededRawSamplesForTesting.removeAll(keepingCapacity: false)
            return []
        }
        let fallback = seededRawSamplesForTesting
        seededRawSamplesForTesting.removeAll(keepingCapacity: false)
        return fallback
    }

    /// Clears any buffered unconditioned Anker Bean raw PCM samples without copying.
    public func clearRawUtterance() {
        lock.lock()
        defer { lock.unlock() }
        seededRawSamplesForTesting.removeAll(keepingCapacity: false)
        guard let handle = rawHandle else { return }
        if vf_bean_clear_raw_utterance(handle) != VoxFFIStatus.ok.rawValue {
            vf_clear_last_error()
        }
    }

    /// Seeds unconditioned `16 kHz` Bean raw samples for deterministic unit tests when raw capture is enabled.
    public func seedRawUtterancePCMForTesting(_ samples: [Float]) {
        lock.lock()
        defer { lock.unlock() }
        guard rawCaptureEnabledShadow, !samples.isEmpty else { return }
        seededRawSamplesForTesting.append(contentsOf: samples)
    }

    func withLockedRawHandle<T>(_ body: (OpaquePointer) throws -> T) throws -> T {
        lock.lock()
        defer { lock.unlock() }
        guard let handle = rawHandle else {
            throw VoxCoreFFIError(
                rawCode: VoxFFIStatus.invalidValue.rawValue,
                detail: "VfBeanHandle already destroyed"
            )
        }
        return try body(handle)
    }
}
