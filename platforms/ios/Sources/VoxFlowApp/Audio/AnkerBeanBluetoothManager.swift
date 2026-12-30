@preconcurrency import CoreBluetooth
import Foundation
import VoxFlowFFI
import VoxFlowSharedIPC
import os

#if canImport(UIKit)
import UIKit
#endif

/// Exhaustive Anker Soundcore Work (`D3200`) lifecycle phase mirrored from `VfBeanPhaseTag` (`0..=9`).
public enum IOSBeanLifecyclePhase: UInt32, Sendable, Equatable, CaseIterable, Codable {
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

    /// True when the Anker Bean BLE link is authenticated and ready to capture speech.
    public var isConnectedAndReady: Bool {
        switch self {
        case .readyIdle, .startingStream, .streamingLive, .drainingTail:
            return true
        case .unpaired, .scanning, .connecting, .handshaking, .awaitingCaseButton, .authLocked:
            return false
        }
    }

    /// True while the Bean is actively starting, streaming, or draining live Opus audio slices.
    public var isStreamingOrDraining: Bool {
        switch self {
        case .startingStream, .streamingLive, .drainingTail:
            return true
        case .unpaired, .scanning, .connecting, .handshaking, .awaitingCaseButton, .authLocked, .readyIdle:
            return false
        }
    }
}

/// Downward BLE GATT transport command polled from `VfBeanHandle`.
public enum IOSBeanTransportCommand: Sendable, Equatable {
    case startScan
    case stopScan
    case connect(targetMac: [UInt8], peripheralHint: String?)
    case disconnect
    case writeGatt(Data)
}

/// Immutable status and synchronization snapshot returned by `AnkerBeanBluetoothManager`.
public struct IOSBeanStatusSnapshot: Sendable, Equatable {
    public static let unpaired = IOSBeanStatusSnapshot(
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

    public let phase: IOSBeanLifecyclePhase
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
        phase: IOSBeanLifecyclePhase,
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

    init(cOutcome: VfBeanDriveOutcome) {
        let resolvedPhase = IOSBeanLifecyclePhase(rawValue: cOutcome.phase_tag) ?? .unpaired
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
        !pairedMac.isEmpty || phase.isConnectedAndReady || phase == .authLocked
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

/// CoreBluetooth central manager and `VfBeanHandle` owner supporting iOS `bluetooth-central` state restoration, lazy TCC creation, RPA MAC rotation matching, and background dictation keep-alive.
public final class AnkerBeanBluetoothManager: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate, @unchecked Sendable {
    public static let serviceUUID = CBUUID(string: "020CF5DA-0000-1000-8000-00805F9B34FB")
    public static let writeCharacteristicUUID = CBUUID(string: "00007777-0000-1000-8000-00805F9B34FB")
    public static let notifyCharacteristicUUID = CBUUID(string: "00008888-0000-1000-8000-00805F9B34FB")
    public static let centralRestoreIdentifier = "com.voxflow.ios.ankerbean.central"
    public static let pairingFilename = "bean_pairing_v1.json"

    public let storageDirectory: URL
    public let enableHardwareBluetooth: Bool

    private let handleLock = NSLock()
    private var beanHandle: OpaquePointer?

    private let bleQueue = DispatchQueue(label: "com.voxflow.ios.ankerbean.ble", qos: .userInitiated)
    private let logger = Logger(subsystem: "com.voxflow.ios.app", category: "AnkerBeanBLE")
    private let stateFlags = OSAllocatedUnfairLock(initialState: (centralInitialized: false, appInBackground: false))

    private var central: CBCentralManager?
    private var activePeripheral: CBPeripheral?
    private var writeCharacteristic: CBCharacteristic?
    private var notifyCharacteristic: CBCharacteristic?
    private var discoveredPeripherals: [UUID: CBPeripheral] = [:]
    private var knownPeripheralsByMac: [Data: CBPeripheral] = [:]
    private var restoredPeripherals: [CBPeripheral] = []

    private var wantsActiveScan: Bool = false
    private var assistScanning: Bool = false
    private var isEstablished: Bool = false
    private var pendingOneClickPairAfterPowerOn: Bool = false
    private var pendingConnectRequest: (targetMac: [UInt8], peripheralHint: String?)?
    private var connectingTargetMac: [UInt8]?
    private var connectingPeripheralHint: String?
    private var lastReportedMaxWrite: Int = 20
    private var mtuPollGeneration: UInt64 = 0

    #if canImport(UIKit) && os(iOS)
    private var backgroundObserver: (any NSObjectProtocol)?
    private var foregroundObserver: (any NSObjectProtocol)?
    private let backgroundTaskLock = NSLock()
    private var activeBackgroundTaskId: UIBackgroundTaskIdentifier = .invalid
    #endif

    /// Callback invoked on BLE state transitions and incoming `00008888` GATT notifications.
    public var onEvent: (@Sendable () -> Void)?

    /// Resolves the shared App Group directory `group.com.voxflow.shared` for `bean_pairing_v1.json` persistence.
    public static func defaultStorageDirectory() -> URL {
        if let groupURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: VoxFlowSharedRing.appGroupIdentifier
        ) {
            return groupURL
        }
        if let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first {
            return docs.appending(path: "VoxFlow", directoryHint: .isDirectory)
        }
        return FileManager.default.temporaryDirectory.appending(path: "voxflow-ios", directoryHint: .isDirectory)
    }

    public init(
        storageDirectory: URL? = nil,
        enableHardwareBluetooth: Bool = true
    ) {
        let resolvedDir = storageDirectory ?? Self.defaultStorageDirectory()
        self.storageDirectory = resolvedDir
        self.enableHardwareBluetooth = enableHardwareBluetooth

        var created: OpaquePointer?
        let rc = resolvedDir.path(percentEncoded: false).withCString { dirPtr in
            vf_bean_create(dirPtr, &created)
        }
        if rc == VF_OK.rawValue {
            self.beanHandle = created
        }
        super.init()

        if rc != VF_OK.rawValue {
            logger.error("vf_bean_create failed status=\(rc, privacy: .public)")
        }
        installApplicationLifecycleObservers()
    }

    deinit {
        removeApplicationLifecycleObservers()
        endActiveBackgroundTaskIfNeeded()
        handleLock.lock()
        let raw = beanHandle
        beanHandle = nil
        handleLock.unlock()
        if let raw {
            vf_bean_destroy(raw)
        }
    }

    /// True when `bean_pairing_v1.json` already exists inside `storageDirectory`.
    public var hasPersistedBeanPairing: Bool {
        let fileURL = storageDirectory.appending(path: Self.pairingFilename, directoryHint: .notDirectory)
        return FileManager.default.fileExists(atPath: fileURL.path(percentEncoded: false))
    }

    /// True once `CBCentralManager` has been lazily instantiated on `bleQueue`.
    public var isCentralManagerInitialized: Bool {
        stateFlags.withLock { $0.centralInitialized }
    }

    /// Updates foreground or background scan filter mode safely across concurrency domains.
    public func setApplicationInBackground(_ inBackground: Bool) {
        stateFlags.withLock { $0.appInBackground = inBackground }
        bleQueue.async { [weak self] in
            guard let self,
                  let c = self.central,
                  c.state == .poweredOn,
                  (self.wantsActiveScan || self.assistScanning)
            else {
                return
            }
            c.scanForPeripherals(
                withServices: self.currentScanServicesFilter(),
                options: [CBCentralManagerScanOptionAllowDuplicatesKey: false]
            )
        }
    }

    /// Lazily starts `CBCentralManager` only when `bean_pairing_v1.json` exists in `group.com.voxflow.shared`.
    public func activateIfPersistedPairingExists() {
        guard hasPersistedBeanPairing else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            _ = self.ensureCentralManagerOnQueue()
            self.drainTransportCommandsOnQueue()
        }
    }

    /// Starts an 8-second one-click BLE pairing scan, lazily creating `CBCentralManager` on first tap.
    public func pairOneClick(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        withLockedBeanHandle { handle in
            _ = vf_bean_pair_one_click(handle, now.rawValue)
        }
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            let c = self.ensureCentralManagerOnQueue()
            if c?.state != .poweredOn {
                self.pendingOneClickPairAfterPowerOn = true
            }
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Unpairs the stored `D3200`, deletes `bean_pairing_v1.json`, and drops any active BLE connection.
    public func unpair(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        withLockedBeanHandle { handle in
            _ = vf_bean_unpair(handle, now.rawValue)
        }
        endActiveBackgroundTaskIfNeeded()
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.pendingOneClickPairAfterPowerOn = false
            self.pendingConnectRequest = nil
            self.restoredPeripherals.removeAll()
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Toggles `HotMicStandby` (`0 ms` pre-roll audio streaming while connected and idle).
    public func setHotMicStandby(_ enabled: Bool, now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        withLockedBeanHandle { handle in
            _ = vf_bean_set_hot_mic_standby(handle, enabled, now.rawValue)
        }
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
    }

    /// Imports `d3200-auth.json` or `BeanBindingCredentials` UTF-8 JSON and drains queued auth frames.
    @discardableResult
    public func importCredentialsJSON(
        _ json: String,
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) -> Bool {
        let utf8 = Array(json.utf8)
        let rc: Int32 = withLockedBeanHandle { handle in
            utf8.withUnsafeBufferPointer { buf in
                guard let base = buf.baseAddress else {
                    return vf_bean_import_credentials_json(handle, nil, 0, now.rawValue)
                }
                return base.withMemoryRebound(to: CChar.self, capacity: buf.count) { ptr in
                    vf_bean_import_credentials_json(handle, ptr, buf.count, now.rawValue)
                }
            }
        } ?? VF_ERR_INVALID_VALUE.rawValue
        guard rc == VF_OK.rawValue else {
            logger.error("Rejected Anker Bean credentials JSON status=\(rc, privacy: .public)")
            return false
        }
        guard enableHardwareBluetooth else { return true }
        bleQueue.async { [weak self] in
            guard let self else { return }
            self.drainTransportCommandsOnQueue()
            self.onEvent?()
        }
        return true
    }

    /// Feeds a BLE discovery observation directly into `VfBeanHandle` (used by CoreBluetooth and deterministic unit tests).
    public func deliverDiscovery(
        peripheralId: String,
        localName: String?,
        rssi: Int16,
        serviceMatched: Bool,
        manufacturerData: Data = Data(),
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) {
        withLockedBeanHandle { handle in
            _ = peripheralId.withCString { idPtr -> Int32 in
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
        }
    }

    /// Feeds a GATT ready event directly into `VfBeanHandle`.
    public func deliverConnected(
        peripheralId: String,
        maxWriteLen: Int,
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) {
        withLockedBeanHandle { handle in
            _ = peripheralId.withCString { idPtr in
                vf_bean_on_connected(handle, idPtr, max(20, maxWriteLen), now.rawValue)
            }
        }
    }

    /// Feeds an MTU write limit update into `VfBeanHandle`.
    public func deliverMtuUpdated(
        maxWriteLen: Int,
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) {
        withLockedBeanHandle { handle in
            _ = vf_bean_on_mtu_updated(handle, max(20, maxWriteLen), now.rawValue)
        }
    }

    /// Feeds a GATT link disconnect into `VfBeanHandle`.
    public func deliverDisconnected(now: Millis = VoxFlowSharedRing.monotonicMillis()) {
        withLockedBeanHandle { handle in
            _ = vf_bean_on_disconnected(handle, now.rawValue)
        }
    }

    /// Feeds raw BLE GATT notification bytes from characteristic `00008888` into `VfBeanHandle`.
    public func deliverGattNotify(
        _ payload: Data,
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) {
        guard !payload.isEmpty else { return }
        withLockedBeanHandle { handle in
            _ = payload.withUnsafeBytes { rawBuf in
                let ptr = rawBuf.baseAddress?.assumingMemoryBound(to: UInt8.self)
                return vf_bean_on_gatt_notify(handle, ptr, rawBuf.count, now.rawValue)
            }
        }
    }

    /// Polls the next queued downward `IOSBeanTransportCommand` from `VfBeanHandle`.
    public func pollTransportCommand() -> IOSBeanTransportCommand? {
        withLockedBeanHandle { handle -> IOSBeanTransportCommand? in
            var rawCmd = VfBeanTransportCmd()
            var payloadBuffer = [UInt8](repeating: 0, count: 2048)
            var rc = payloadBuffer.withUnsafeMutableBufferPointer { buf in
                vf_bean_poll_transport_cmd(handle, &rawCmd, buf.baseAddress, buf.count)
            }
            if rc == VF_ERR_BUFFER_TOO_SMALL.rawValue && rawCmd.payload_len > payloadBuffer.count {
                payloadBuffer = [UInt8](repeating: 0, count: rawCmd.payload_len + 16)
                rc = payloadBuffer.withUnsafeMutableBufferPointer { buf in
                    vf_bean_poll_transport_cmd(handle, &rawCmd, buf.baseAddress, buf.count)
                }
            }
            guard rc == VF_OK.rawValue else { return nil }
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
                let hint = IOSBeanStatusSnapshot.decodeFixedCString(tuple: rawCmd.peripheral_hint)
                return .connect(targetMac: macBytes, peripheralHint: hint.isEmpty ? nil : hint)
            case UInt32(VF_BEAN_CMD_DISCONNECT.rawValue):
                return .disconnect
            case UInt32(VF_BEAN_CMD_WRITE_GATT.rawValue):
                let count = min(rawCmd.payload_len, payloadBuffer.count)
                return .writeGatt(Data(payloadBuffer.prefix(count)))
            default:
                return nil
            }
        } ?? nil
    }

    /// Reads a non-mutating snapshot of current Anker Bean pairing, battery, and phase state.
    public func statusSnapshot() -> IOSBeanStatusSnapshot {
        withLockedBeanHandle { handle in
            var raw = VfBeanDriveOutcome()
            guard vf_bean_get_status(handle, &raw) == VF_OK.rawValue else {
                return IOSBeanStatusSnapshot.unpaired
            }
            return IOSBeanStatusSnapshot(cOutcome: raw)
        } ?? .unpaired
    }

    /// Advances `VfBeanHandle` against `VoxFlowFFISessionBridge` under deadlock-free lock order (`VoxFlowFFISessionBridge` -> `AnkerBeanBluetoothManager`).
    public func driveSession(
        ffiBridge: VoxFlowFFISessionBridge,
        hostWantsCapture: Bool,
        now: Millis = VoxFlowSharedRing.monotonicMillis()
    ) -> IOSBeanStatusSnapshot {
        let snapshot: IOSBeanStatusSnapshot? = ffiBridge.driveBeanLocked { sessionHandle in
            self.handleLock.lock()
            defer { self.handleLock.unlock() }
            guard let rawBean = self.beanHandle else {
                return IOSBeanStatusSnapshot.unpaired
            }
            var rawOutcome = VfBeanDriveOutcome()
            _ = vf_bean_drive_session(
                rawBean,
                sessionHandle,
                hostWantsCapture,
                now.rawValue,
                &rawOutcome
            )
            return IOSBeanStatusSnapshot(cOutcome: rawOutcome)
        }
        if enableHardwareBluetooth {
            drainTransportCommands()
        }
        return snapshot ?? .unpaired
    }

    /// Asynchronously drains queued BLE transport commands on `bleQueue`.
    public func drainTransportCommands() {
        guard enableHardwareBluetooth else { return }
        bleQueue.async { [weak self] in
            self?.drainTransportCommandsOnQueue()
        }
    }

    /// Holds a UIKit background execution assertion while Bean audio streaming, tail drain, or ANE polish is in flight.
    public func reconcileBackgroundExecutionAssertion(
        beanPhase: IOSBeanLifecyclePhase,
        sessionPhase: SharedSessionPhase
    ) {
        let needsKeepAlive = beanPhase.isStreamingOrDraining
            || sessionPhase == .capturing
            || sessionPhase == .polishing
            || sessionPhase == .injecting
        if needsKeepAlive {
            beginBackgroundTaskIfNeeded()
        } else if sessionPhase == .idle || sessionPhase == .committedWatch {
            endActiveBackgroundTaskIfNeeded()
        }
    }

    @discardableResult
    private func withLockedBeanHandle<T>(_ body: (OpaquePointer) -> T) -> T? {
        handleLock.lock()
        defer { handleLock.unlock() }
        guard let beanHandle else { return nil }
        return body(beanHandle)
    }

    private func currentScanServicesFilter() -> [CBUUID]? {
        let inBackground = stateFlags.withLock { $0.appInBackground }
        return inBackground ? [Self.serviceUUID] : nil
    }

    @discardableResult
    private func ensureCentralManagerOnQueue() -> CBCentralManager? {
        guard enableHardwareBluetooth else { return nil }
        if let central {
            return central
        }
        #if os(iOS)
        let options: [String: Any] = [
            CBCentralManagerOptionRestoreIdentifierKey: Self.centralRestoreIdentifier
        ]
        let created = CBCentralManager(delegate: self, queue: bleQueue, options: options)
        #else
        let created = CBCentralManager(delegate: self, queue: bleQueue)
        #endif
        self.central = created
        stateFlags.withLock { $0.centralInitialized = true }
        return created
    }

    private func drainTransportCommandsOnQueue() {
        while let cmd = pollTransportCommand() {
            executeTransportCommandOnQueue(cmd)
        }
    }

    private func executeTransportCommandOnQueue(_ command: IOSBeanTransportCommand) {
        switch command {
        case .startScan:
            wantsActiveScan = true
            pendingConnectRequest = nil
            guard enableHardwareBluetooth,
                  let c = ensureCentralManagerOnQueue(),
                  c.state == .poweredOn
            else {
                return
            }
            startScanOnQueue(central: c)

        case .stopScan:
            wantsActiveScan = false
            if !assistScanning {
                central?.stopScan()
            }

        case let .connect(targetMac, peripheralHint):
            wantsActiveScan = false
            guard enableHardwareBluetooth,
                  let c = ensureCentralManagerOnQueue()
            else {
                return
            }
            if c.state != .poweredOn {
                pendingConnectRequest = (targetMac, peripheralHint)
                return
            }
            pendingConnectRequest = nil
            startConnectOnQueue(central: c, targetMac: targetMac, peripheralHint: peripheralHint)

        case .disconnect:
            wantsActiveScan = false
            pendingConnectRequest = nil
            stopAssistScanOnQueue()
            isEstablished = false
            connectingTargetMac = nil
            connectingPeripheralHint = nil
            mtuPollGeneration &+= 1
            if let p = activePeripheral {
                central?.cancelPeripheralConnection(p)
            }
            activePeripheral = nil
            writeCharacteristic = nil
            notifyCharacteristic = nil

        case let .writeGatt(payload):
            writeGattPayloadOnQueue(payload)
        }
    }

    private func startScanOnQueue(central: CBCentralManager) {
        let existing = restoredPeripherals + central.retrieveConnectedPeripherals(withServices: [Self.serviceUUID])
        restoredPeripherals.removeAll()
        for p in existing {
            discoveredPeripherals[p.identifier] = p
            deliverDiscovery(
                peripheralId: p.identifier.uuidString,
                localName: p.name,
                rssi: -35,
                serviceMatched: true,
                manufacturerData: Data()
            )
        }
        central.scanForPeripherals(
            withServices: currentScanServicesFilter(),
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: false]
        )
        drainTransportCommandsOnQueue()
    }

    private func startConnectOnQueue(
        central: CBCentralManager,
        targetMac: [UInt8],
        peripheralHint: String?
    ) {
        isEstablished = false
        writeCharacteristic = nil
        notifyCharacteristic = nil
        mtuPollGeneration &+= 1

        let hasRealMac = targetMac.count == 6 && targetMac.contains(where: { $0 != 0 })
        connectingTargetMac = hasRealMac ? targetMac : nil
        connectingPeripheralHint = peripheralHint

        let connectedPool = restoredPeripherals + central.retrieveConnectedPeripherals(withServices: [Self.serviceUUID])
        restoredPeripherals.removeAll()
        if let matchedConnected = connectedPool.first(where: { $0.identifier.uuidString == peripheralHint })
            ?? (peripheralHint == nil ? connectedPool.first : nil)
            ?? (connectedPool.count == 1 ? connectedPool.first : nil)
        {
            discoveredPeripherals[matchedConnected.identifier] = matchedConnected
            activePeripheral = matchedConnected
            matchedConnected.delegate = self
            stopAssistScanOnQueue()
            if matchedConnected.state == .connected {
                matchedConnected.discoverServices(nil)
            } else {
                central.connect(matchedConnected, options: nil)
            }
            return
        }

        var candidate: CBPeripheral?
        if hasRealMac, let byMac = knownPeripheralsByMac[Data(targetMac)] {
            candidate = byMac
        }
        if candidate == nil,
           let hint = peripheralHint,
           let uuid = UUID(uuidString: hint)
        {
            candidate = discoveredPeripherals[uuid]
                ?? central.retrievePeripherals(withIdentifiers: [uuid]).first
        }

        if let candidate {
            discoveredPeripherals[candidate.identifier] = candidate
            activePeripheral = candidate
            candidate.delegate = self
            if candidate.state == .connected {
                stopAssistScanOnQueue()
                candidate.discoverServices(nil)
                return
            }
            central.connect(candidate, options: nil)
        }

        assistScanning = true
        central.scanForPeripherals(
            withServices: currentScanServicesFilter(),
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: false]
        )
    }

    private func stopAssistScanOnQueue() {
        guard assistScanning else { return }
        assistScanning = false
        if !wantsActiveScan {
            central?.stopScan()
        }
    }

    private func writeGattPayloadOnQueue(_ payload: Data) {
        guard !payload.isEmpty,
              let p = activePeripheral,
              let writeCh = writeCharacteristic,
              p.state == .connected
        else {
            return
        }
        let writeType: CBCharacteristicWriteType = writeCh.properties.contains(.writeWithoutResponse)
            ? .withoutResponse
            : .withResponse
        let chunkLen = max(20, p.maximumWriteValueLength(for: writeType))
        if isEstablished && chunkLen > lastReportedMaxWrite {
            lastReportedMaxWrite = chunkLen
            deliverMtuUpdated(maxWriteLen: chunkLen)
        }
        var offset = 0
        while offset < payload.count {
            let end = min(offset + chunkLen, payload.count)
            let slice = payload.subdata(in: offset..<end)
            p.writeValue(slice, for: writeCh, type: writeType)
            offset = end
        }
    }

    private func scheduleMtuPollIfNeededOnQueue(peripheral: CBPeripheral, writeChar: CBCharacteristic) {
        let writeType: CBCharacteristicWriteType = writeChar.properties.contains(.writeWithoutResponse)
            ? .withoutResponse
            : .withResponse
        guard lastReportedMaxWrite <= 20 else { return }
        mtuPollGeneration &+= 1
        let expectedGen = mtuPollGeneration
        let targetID = peripheral.identifier
        pollMtuStepOnQueue(
            expectedGen: expectedGen,
            targetID: targetID,
            writeType: writeType,
            remaining: 40
        )
    }

    private func pollMtuStepOnQueue(
        expectedGen: UInt64,
        targetID: UUID,
        writeType: CBCharacteristicWriteType,
        remaining: Int
    ) {
        bleQueue.asyncAfter(deadline: .now() + .milliseconds(60)) { [weak self] in
            guard let self,
                  self.isEstablished,
                  self.mtuPollGeneration == expectedGen,
                  let currentP = self.activePeripheral,
                  currentP.identifier == targetID,
                  currentP.state == .connected
            else {
                return
            }
            let updated = max(20, currentP.maximumWriteValueLength(for: writeType))
            if updated > self.lastReportedMaxWrite {
                self.lastReportedMaxWrite = updated
                self.deliverMtuUpdated(maxWriteLen: updated)
                self.drainTransportCommandsOnQueue()
                self.onEvent?()
                return
            }
            if remaining > 1 {
                self.pollMtuStepOnQueue(
                    expectedGen: expectedGen,
                    targetID: targetID,
                    writeType: writeType,
                    remaining: remaining - 1
                )
            }
        }
    }

    #if os(iOS)
    public func centralManager(_ central: CBCentralManager, willRestoreState dict: [String: Any]) {
        let peripherals = dict[CBCentralManagerRestoredStatePeripheralsKey] as? [CBPeripheral] ?? []
        restoredPeripherals = peripherals
        for p in peripherals {
            discoveredPeripherals[p.identifier] = p
            p.delegate = self
            if p.state == .connected {
                activePeripheral = p
            }
        }
        logger.notice("Restored CoreBluetooth state count=\(peripherals.count, privacy: .public)")
    }
    #endif

    public func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state == .poweredOn {
            if pendingOneClickPairAfterPowerOn {
                pendingOneClickPairAfterPowerOn = false
                if statusSnapshot().phase == .unpaired {
                    withLockedBeanHandle { handle in
                        _ = vf_bean_pair_one_click(handle, VoxFlowSharedRing.monotonicMillis().rawValue)
                    }
                }
            }
            if let restoredConnected = restoredPeripherals.first(where: { $0.state == .connected }) {
                restoredPeripherals.removeAll { $0.identifier == restoredConnected.identifier }
                activePeripheral = restoredConnected
                restoredConnected.delegate = self
                restoredConnected.discoverServices(nil)
            }
            drainTransportCommandsOnQueue()
            if let req = pendingConnectRequest {
                pendingConnectRequest = nil
                startConnectOnQueue(
                    central: central,
                    targetMac: req.targetMac,
                    peripheralHint: req.peripheralHint
                )
            } else if wantsActiveScan {
                startScanOnQueue(central: central)
            }
            onEvent?()
        } else if central.state == .poweredOff || central.state == .unauthorized || central.state == .unsupported {
            assistScanning = false
            if isEstablished {
                isEstablished = false
                deliverDisconnected()
                onEvent?()
            }
        }
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDiscover peripheral: CBPeripheral,
        advertisementData: [String: Any],
        rssi RSSI: NSNumber
    ) {
        discoveredPeripherals[peripheral.identifier] = peripheral

        let serviceUUIDs = (advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID] ?? [])
            + (advertisementData[CBAdvertisementDataOverflowServiceUUIDsKey] as? [CBUUID] ?? [])
            + Array((advertisementData[CBAdvertisementDataServiceDataKey] as? [CBUUID: Data] ?? [:]).keys)
        let serviceMatched = serviceUUIDs.contains {
            $0 == Self.serviceUUID || $0.uuidString.uppercased().contains("F5DA")
        }
        let mfrData = (advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data) ?? Data()
        let localName = (advertisementData[CBAdvertisementDataLocalNameKey] as? String) ?? peripheral.name

        if mfrData.count >= 6 {
            knownPeripheralsByMac[Data(mfrData.prefix(6))] = peripheral
        }

        if assistScanning {
            let macMatched: Bool
            if let targetMac = connectingTargetMac, mfrData.count >= 6 {
                macMatched = Array(mfrData.prefix(6)) == targetMac
            } else {
                macMatched = false
            }
            let hintMatched = (connectingTargetMac == nil)
                && (connectingPeripheralHint == peripheral.identifier.uuidString)

            if macMatched || hintMatched {
                stopAssistScanOnQueue()
                if let prev = activePeripheral, prev.identifier != peripheral.identifier {
                    central.cancelPeripheralConnection(prev)
                }
                activePeripheral = peripheral
                peripheral.delegate = self
                if peripheral.state == .connected {
                    peripheral.discoverServices(nil)
                } else if peripheral.state != .connecting {
                    central.connect(peripheral, options: nil)
                }
            }
        }

        guard serviceMatched || (localName?.isEmpty == false) || mfrData.count >= 7 else {
            return
        }

        deliverDiscovery(
            peripheralId: peripheral.identifier.uuidString,
            localName: localName,
            rssi: Int16(clamping: RSSI.intValue),
            serviceMatched: serviceMatched,
            manufacturerData: mfrData
        )
        drainTransportCommandsOnQueue()
        onEvent?()
    }

    public func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        logger.notice("Connected Anker Bean peripheral id=\(peripheral.identifier.uuidString, privacy: .public)")
        stopAssistScanOnQueue()
        activePeripheral = peripheral
        writeCharacteristic = nil
        notifyCharacteristic = nil
        peripheral.delegate = self
        peripheral.discoverServices(nil)
    }

    public func centralManager(
        _ central: CBCentralManager,
        didFailToConnect peripheral: CBPeripheral,
        error: (any Error)?
    ) {
        guard peripheral.identifier == activePeripheral?.identifier, !assistScanning else { return }
        isEstablished = false
        deliverDisconnected()
        drainTransportCommandsOnQueue()
        onEvent?()
    }

    public func centralManager(
        _ central: CBCentralManager,
        didDisconnectPeripheral peripheral: CBPeripheral,
        error: (any Error)?
    ) {
        guard peripheral.identifier == activePeripheral?.identifier else { return }
        let wasEstablished = isEstablished
        isEstablished = false
        mtuPollGeneration &+= 1
        writeCharacteristic = nil
        notifyCharacteristic = nil
        if wasEstablished {
            logger.notice("Anker Bean disconnected; entering auto-reconnect")
            deliverDisconnected()
            drainTransportCommandsOnQueue()
            onEvent?()
        }
    }

    public func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: (any Error)?) {
        let services = peripheral.services ?? []
        guard !services.isEmpty else {
            central?.cancelPeripheralConnection(peripheral)
            return
        }
        let ordered = services.sorted { lhs, _ in lhs.uuid == Self.serviceUUID }
        for service in ordered {
            peripheral.discoverCharacteristics(nil, for: service)
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didDiscoverCharacteristicsFor service: CBService,
        error: (any Error)?
    ) {
        let chars = service.characteristics ?? []
        for ch in chars where ch.uuid == Self.writeCharacteristicUUID {
            if writeCharacteristic == nil {
                writeCharacteristic = ch
            }
        }
        for ch in chars where ch.uuid == Self.notifyCharacteristicUUID {
            if ch.properties.contains(.notify) || ch.properties.contains(.indicate) {
                notifyCharacteristic = ch
                peripheral.setNotifyValue(true, for: ch)
            }
        }
        if let notifyCh = notifyCharacteristic, notifyCh.isNotifying {
            completeGattReadyIfPossibleOnQueue(peripheral: peripheral)
        }
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateNotificationStateFor characteristic: CBCharacteristic,
        error: (any Error)?
    ) {
        if error != nil {
            central?.cancelPeripheralConnection(peripheral)
            return
        }
        guard characteristic.uuid == Self.notifyCharacteristicUUID, characteristic.isNotifying else {
            return
        }
        notifyCharacteristic = characteristic
        completeGattReadyIfPossibleOnQueue(peripheral: peripheral)
    }

    private func completeGattReadyIfPossibleOnQueue(peripheral: CBPeripheral) {
        guard !isEstablished,
              let writeCh = writeCharacteristic,
              let notifyCh = notifyCharacteristic,
              notifyCh.isNotifying
        else {
            return
        }
        let writeType: CBCharacteristicWriteType = writeCh.properties.contains(.writeWithoutResponse)
            ? .withoutResponse
            : .withResponse
        let maxWrite = max(20, peripheral.maximumWriteValueLength(for: writeType))
        isEstablished = true
        connectingTargetMac = nil
        connectingPeripheralHint = nil
        lastReportedMaxWrite = maxWrite

        logger.notice("Anker Bean GATT ready maxWrite=\(maxWrite, privacy: .public)")
        deliverConnected(
            peripheralId: peripheral.identifier.uuidString,
            maxWriteLen: maxWrite
        )
        drainTransportCommandsOnQueue()
        scheduleMtuPollIfNeededOnQueue(peripheral: peripheral, writeChar: writeCh)
        onEvent?()
    }

    public func peripheral(
        _ peripheral: CBPeripheral,
        didUpdateValueFor characteristic: CBCharacteristic,
        error: (any Error)?
    ) {
        guard error == nil,
              characteristic.uuid == Self.notifyCharacteristicUUID,
              let value = characteristic.value,
              !value.isEmpty
        else {
            return
        }
        beginBackgroundTaskIfNeeded()
        deliverGattNotify(value)
        drainTransportCommandsOnQueue()
        onEvent?()
    }

    private func installApplicationLifecycleObservers() {
        #if canImport(UIKit) && os(iOS)
        let center = NotificationCenter.default
        backgroundObserver = center.addObserver(
            forName: UIApplication.didEnterBackgroundNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.setApplicationInBackground(true)
        }
        foregroundObserver = center.addObserver(
            forName: UIApplication.willEnterForegroundNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.setApplicationInBackground(false)
        }
        Task { @MainActor [weak self] in
            let isBg = (UIApplication.shared.applicationState == .background)
            self?.setApplicationInBackground(isBg)
        }
        #endif
    }

    private func removeApplicationLifecycleObservers() {
        #if canImport(UIKit) && os(iOS)
        if let backgroundObserver {
            NotificationCenter.default.removeObserver(backgroundObserver)
        }
        if let foregroundObserver {
            NotificationCenter.default.removeObserver(foregroundObserver)
        }
        #endif
    }

    private func beginBackgroundTaskIfNeeded() {
        #if canImport(UIKit) && os(iOS)
        let alreadyActive = backgroundTaskLock.withLock { activeBackgroundTaskId != .invalid }
        guard !alreadyActive else { return }

        Task { @MainActor [weak self] in
            self?.startUIKitBackgroundTaskOnMainActor()
        }
        #endif
    }

    #if canImport(UIKit) && os(iOS)
    @MainActor
    private func startUIKitBackgroundTaskOnMainActor() {
        let shouldStart = backgroundTaskLock.withLock { activeBackgroundTaskId == .invalid }
        guard shouldStart else { return }
        let taskId = UIApplication.shared.beginBackgroundTask(
            withName: "com.voxflow.ios.ankerbean.dictation"
        ) { [weak self] in
            self?.endActiveBackgroundTaskIfNeeded()
        }
        backgroundTaskLock.withLock {
            activeBackgroundTaskId = taskId
        }
    }
    #endif

    private func endActiveBackgroundTaskIfNeeded() {
        #if canImport(UIKit) && os(iOS)
        let taskId = backgroundTaskLock.withLock { () -> UIBackgroundTaskIdentifier in
            let current = activeBackgroundTaskId
            activeBackgroundTaskId = .invalid
            return current
        }
        guard taskId != .invalid else { return }

        Task { @MainActor in
            UIApplication.shared.endBackgroundTask(taskId)
        }
        #endif
    }
}
